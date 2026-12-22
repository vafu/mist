#![allow(clippy::missing_errors_doc)]
#![allow(clippy::unused_self)]
//! File transfer extension for Mist.
//!
//! Offers travel over the `files` channel and authorize one blob hash per
//! offered file. Accepted offers are exported into the configured inbox.

use std::collections::HashMap;
use std::fmt::Debug;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use mist_ext_blobs::{BlobService, LeasedBlob};
use mist_sdk::{ChannelError, ChannelHandler, DeviceInfo, Extension, Host};
use prost::Message;
use thiserror::Error;
use tokio::sync::{Mutex as AsyncMutex, broadcast};

#[allow(clippy::all, clippy::pedantic)]
mod wire {
    include!(concat!(env!("OUT_DIR"), "/mist.v1.rs"));
}

/// A file made available to trusted peers.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileShare {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub ticket: String,
}

/// A file offered by another authenticated device.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileOffer {
    pub source_endpoint_id: String,
    pub source_device: DeviceInfo,
    pub id: String,
    pub name: String,
    pub size: u64,
    pub ticket: String,
}

/// A file accepted and written into the inbox.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReceivedFile {
    pub source_endpoint_id: String,
    pub source_device: DeviceInfo,
    pub name: String,
    pub path: String,
    pub size: u64,
}

/// Failure while sharing or receiving a file.
#[cfg_attr(feature = "ffi", derive(uniffi::Error))]
#[derive(Debug, Error)]
pub enum TransferError {
    #[error("invalid endpoint ID: {reason}")]
    InvalidEndpointId { reason: String },
    #[error("unknown paired device {endpoint_id}")]
    UnknownDevice { endpoint_id: String },
    #[error("no file was shared at {path}")]
    Unreadable { path: String, reason: String },
    #[error("no device is selected")]
    NoSelectedDevices,
    #[error("file or directory is empty: {path}")]
    Empty { path: String },
    #[error("the destination directory is not writable: {reason}")]
    Destination { reason: String },
    #[error("no inbox directory is configured for incoming files")]
    InboxNotConfigured,
    #[error("the file offer {id} is no longer available")]
    UnknownOffer { id: String },
    #[error("the file is only available from an untrusted device")]
    UntrustedSource,
    #[error("file exceeds the maximum allowed size")]
    TooLarge,
    #[error("downloaded file size is {actual}, offer declared {expected}")]
    SizeMismatch { expected: u64, actual: u64 },
    #[error("file executor failed: {reason}")]
    Executor { reason: String },
    #[error("file transfer failed: {reason}")]
    Transport { reason: String },
    #[error("the Mist file offer stream is closed")]
    Closed,
    #[error("file subscriber missed {count} events")]
    Lagged { count: u64 },
}

/// Reactive stream of file offers from peers.
#[async_trait]
pub trait FileOfferStream: Send + Sync + Debug {
    async fn next(&self) -> Result<FileOffer, TransferError>;
}

/// Reactive stream of files accepted into the inbox.
#[async_trait]
pub trait FileInboxStream: Send + Sync + Debug {
    async fn next(&self) -> Result<ReceivedFile, TransferError>;
}

/// Shares files with trusted peers and downloads their offers.
#[async_trait]
pub trait FileTransfer: Send + Sync + Debug {
    async fn share(&self, path: String, targets: Vec<String>) -> Result<FileShare, TransferError>;
    fn subscribe(&self) -> Arc<dyn FileOfferStream>;
    async fn accept(&self, offer: FileOffer) -> Result<String, TransferError>;
    fn subscribe_inbox(&self) -> Arc<dyn FileInboxStream>;
}

const CHANNEL: &str = "files";
const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_ACTIVE_LEASES: usize = 64;

/// Extension implementation attached to a Mist runtime.
#[derive(Debug)]
pub struct FilesExtension {
    shared: Arc<Shared>,
    files: Arc<FilesService>,
}

impl FilesExtension {
    #[must_use]
    pub fn new(blobs: Arc<dyn BlobService>, inbox_directory: Option<PathBuf>) -> Arc<Self> {
        let shared = Arc::new(Shared::new(blobs, inbox_directory));
        let files = Arc::new(FilesService {
            shared: Arc::clone(&shared),
        });
        Arc::new(Self { shared, files })
    }

    #[must_use]
    pub fn files(&self) -> Arc<dyn FileTransfer> {
        self.files.clone()
    }
}

#[async_trait]
impl Extension for FilesExtension {
    fn descriptor(&self) -> mist_sdk::ExtensionDescriptor {
        mist_sdk::ExtensionDescriptor {
            id: "files".to_owned(),
            version: "1".to_owned(),
            channels: vec![CHANNEL.to_owned()],
            protocols: Vec::new(),
        }
    }

    async fn attach(&self, host: Arc<dyn Host>) -> Result<(), mist_sdk::HostError> {
        *self
            .shared
            .host
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(host.clone());
        let handler: Arc<dyn ChannelHandler> = Arc::new(FilesHandler {
            shared: Arc::clone(&self.shared),
        });
        host.attach_channel(CHANNEL.to_owned(), handler)
    }

    async fn shutdown(&self) -> Result<(), mist_sdk::HostError> {
        self.shared.release_all_leases();
        self.shared
            .offers_by_id
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        Ok(())
    }
}

#[derive(Debug)]
struct Shared {
    host: Mutex<Option<Arc<dyn Host>>>,
    blobs: Arc<dyn BlobService>,
    inbox_directory: Option<PathBuf>,
    offers: broadcast::Sender<FileOffer>,
    received: broadcast::Sender<ReceivedFile>,
    leases: Mutex<Vec<LeasedBlob>>,
    offers_by_id: Mutex<HashMap<String, FileOffer>>,
}

impl Shared {
    fn new(blobs: Arc<dyn BlobService>, inbox_directory: Option<PathBuf>) -> Self {
        let (offers, _) = broadcast::channel(64);
        let (received, _) = broadcast::channel(64);
        Self {
            host: Mutex::new(None),
            blobs,
            inbox_directory,
            offers,
            received,
            leases: Mutex::new(Vec::new()),
            offers_by_id: Mutex::new(HashMap::new()),
        }
    }

    fn host(&self) -> Result<Arc<dyn Host>, TransferError> {
        self.host
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| TransferError::Transport {
                reason: "extension is not attached".to_owned(),
            })
    }

    fn keep_lease(&self, blob: LeasedBlob) {
        let mut leases = self.leases.lock().unwrap_or_else(PoisonError::into_inner);
        while leases.len() >= MAX_ACTIVE_LEASES {
            if let Some(oldest) = leases.first().cloned() {
                leases.remove(0);
                self.blobs.release(oldest.lease_id);
            } else {
                break;
            }
        }
        leases.push(blob);
    }

    fn release_all_leases(&self) {
        let leases =
            std::mem::take(&mut *self.leases.lock().unwrap_or_else(PoisonError::into_inner));
        for lease in leases {
            self.blobs.release(lease.lease_id);
        }
    }

    fn resolve_targets(
        &self,
        host: &Arc<dyn Host>,
        targets: Vec<String>,
    ) -> Result<Vec<String>, TransferError> {
        let devices = host.device_manager().list();
        if targets.is_empty() {
            let selected = devices
                .into_iter()
                .filter(|device| device.selected)
                .map(|device| device.endpoint_id)
                .collect::<Vec<_>>();
            if selected.is_empty() {
                return Err(TransferError::NoSelectedDevices);
            }
            return Ok(selected);
        }
        for target in &targets {
            if !devices.iter().any(|device| &device.endpoint_id == target) {
                return Err(TransferError::UnknownDevice {
                    endpoint_id: target.clone(),
                });
            }
        }
        Ok(targets)
    }
}

#[derive(Debug)]
struct FilesService {
    shared: Arc<Shared>,
}

fn encode_offer(offer: &FileShare) -> wire::FileOffer {
    wire::FileOffer {
        id: offer.id.clone(),
        name: offer.name.clone(),
        size: offer.size,
        ticket: offer.ticket.clone(),
    }
}

fn decode_offer(
    offer: wire::FileOffer,
    blobs: &Arc<dyn BlobService>,
) -> Result<wire::FileOffer, TransferError> {
    if offer.id.is_empty() || offer.id.len() > 128 {
        return Err(TransferError::Transport {
            reason: "invalid file offer id".to_owned(),
        });
    }
    if offer.name.is_empty() || offer.name.len() > 255 {
        return Err(TransferError::Transport {
            reason: "invalid file offer name".to_owned(),
        });
    }
    if offer.size == 0 {
        return Err(TransferError::Transport {
            reason: "invalid file offer size".to_owned(),
        });
    }
    if offer.size > MAX_FILE_BYTES {
        return Err(TransferError::TooLarge);
    }
    let ticket = blobs
        .inspect_ticket(&offer.ticket)
        .map_err(|_| TransferError::Transport {
            reason: "invalid file offer ticket".to_owned(),
        })?;
    if ticket.recursive {
        return Err(TransferError::Transport {
            reason: "invalid file offer ticket".to_owned(),
        });
    }
    Ok(offer)
}

fn safe_file_name(name: &str) -> Result<&str, TransferError> {
    let mut components = std::path::Path::new(name).components();
    let Some(std::path::Component::Normal(_component)) = components.next() else {
        return Err(TransferError::Transport {
            reason: "invalid file name".to_owned(),
        });
    };
    if components.next().is_some() {
        return Err(TransferError::Transport {
            reason: "invalid file name".to_owned(),
        });
    }
    Ok(name)
}

#[async_trait]
impl FileTransfer for FilesService {
    async fn share(&self, path: String, targets: Vec<String>) -> Result<FileShare, TransferError> {
        let host = self.shared.host()?;
        let metadata = std::fs::metadata(&path).map_err(|error| TransferError::Unreadable {
            path: path.clone(),
            reason: error.to_string(),
        })?;
        if !metadata.is_file() {
            return Err(TransferError::Unreadable {
                path: path.clone(),
                reason: "path is not a regular file".to_owned(),
            });
        }
        if metadata.len() == 0 {
            return Err(TransferError::Empty { path });
        }
        if metadata.len() > MAX_FILE_BYTES {
            return Err(TransferError::TooLarge);
        }
        let name = std::path::Path::new(&path)
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| TransferError::Unreadable {
                path: path.clone(),
                reason: "the path has no file name".to_owned(),
            })?
            .to_owned();
        let blob = self
            .shared
            .blobs
            .import_file(PathBuf::from(&path))
            .await
            .map_err(|error| TransferError::Unreadable {
                path,
                reason: error.to_string(),
            })?;
        let id = blob.hash.clone();
        self.shared.keep_lease(blob.clone());
        let share = FileShare {
            id,
            name,
            size: metadata.len(),
            ticket: blob.ticket.clone(),
        };
        let frame = encode_offer(&share).encode_to_vec();
        let targets = self.shared.resolve_targets(&host, targets)?;
        for target in &targets {
            self.shared.blobs.authorize(target, &blob.hash);
        }
        for target in targets {
            host.send(
                target,
                CHANNEL.to_owned(),
                frame.clone(),
                Some(share.id.clone()),
            )
            .await
            .map_err(|error| TransferError::Transport {
                reason: error.to_string(),
            })?;
        }
        Ok(share)
    }

    fn subscribe(&self) -> Arc<dyn FileOfferStream> {
        Arc::new(OfferStream {
            receiver: Arc::new(AsyncMutex::new(self.shared.offers.subscribe())),
        })
    }

    async fn accept(&self, offer: FileOffer) -> Result<String, TransferError> {
        let host = self.shared.host()?;
        let source_device = host
            .device_manager()
            .get(offer.source_endpoint_id.clone())
            .map_err(|_| TransferError::UntrustedSource)?
            .device;
        let known = self
            .shared
            .offers_by_id
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&offer.id)
            .cloned()
            .ok_or_else(|| TransferError::UnknownOffer {
                id: offer.id.clone(),
            })?;
        if known.source_endpoint_id != offer.source_endpoint_id || known.ticket != offer.ticket {
            return Err(TransferError::UnknownOffer { id: offer.id });
        }
        if offer.size == 0 || offer.size > MAX_FILE_BYTES {
            return Err(TransferError::TooLarge);
        }
        let inbox = self
            .shared
            .inbox_directory
            .clone()
            .ok_or(TransferError::InboxNotConfigured)?;
        let ticket = self
            .shared
            .blobs
            .inspect_ticket(&offer.ticket)
            .map_err(|error| TransferError::Transport {
                reason: error.to_string(),
            })?;
        if ticket.recursive || ticket.provider_id != offer.source_endpoint_id {
            return Err(TransferError::UntrustedSource);
        }
        self.shared
            .blobs
            .download(&offer.source_endpoint_id, &ticket.hash)
            .await
            .map_err(|error| TransferError::Transport {
                reason: error.to_string(),
            })?;
        let actual = self
            .shared
            .blobs
            .blob_size(&ticket.hash)
            .await
            .map_err(|error| TransferError::Transport {
                reason: error.to_string(),
            })?;
        if actual != offer.size {
            return Err(TransferError::SizeMismatch {
                expected: offer.size,
                actual,
            });
        }
        let file_name = safe_file_name(&offer.name)?;
        let path = self
            .shared
            .blobs
            .export_unique(&ticket.hash, inbox.clone(), file_name)
            .await
            .map_err(|error| TransferError::Destination {
                reason: error.to_string(),
            })?;
        let _ = self.shared.received.send(ReceivedFile {
            source_endpoint_id: offer.source_endpoint_id,
            source_device,
            name: offer.name,
            path: path.to_string_lossy().into_owned(),
            size: offer.size,
        });
        Ok(path.to_string_lossy().into_owned())
    }

    fn subscribe_inbox(&self) -> Arc<dyn FileInboxStream> {
        Arc::new(InboxStream {
            receiver: Arc::new(AsyncMutex::new(self.shared.received.subscribe())),
        })
    }
}

#[derive(Debug)]
struct OfferStream {
    receiver: Arc<AsyncMutex<broadcast::Receiver<FileOffer>>>,
}

#[async_trait]
impl FileOfferStream for OfferStream {
    async fn next(&self) -> Result<FileOffer, TransferError> {
        self.receiver
            .lock()
            .await
            .recv()
            .await
            .map_err(|error| match error {
                broadcast::error::RecvError::Closed => TransferError::Closed,
                broadcast::error::RecvError::Lagged(count) => TransferError::Lagged { count },
            })
    }
}

#[derive(Debug)]
struct InboxStream {
    receiver: Arc<AsyncMutex<broadcast::Receiver<ReceivedFile>>>,
}

#[async_trait]
impl FileInboxStream for InboxStream {
    async fn next(&self) -> Result<ReceivedFile, TransferError> {
        self.receiver
            .lock()
            .await
            .recv()
            .await
            .map_err(|error| match error {
                broadcast::error::RecvError::Closed => TransferError::Closed,
                broadcast::error::RecvError::Lagged(count) => TransferError::Lagged { count },
            })
    }
}

#[derive(Debug)]
struct FilesHandler {
    shared: Arc<Shared>,
}

#[async_trait]
impl ChannelHandler for FilesHandler {
    async fn handle_frame(&self, source: String, payload: Vec<u8>) -> Result<(), ChannelError> {
        let offer =
            wire::FileOffer::decode(payload.as_slice()).map_err(|error| error.to_string())?;
        let offer = decode_offer(offer, &self.shared.blobs).map_err(|error| error.to_string())?;
        let ticket = self
            .shared
            .blobs
            .inspect_ticket(&offer.ticket)
            .map_err(|error| error.to_string())?;
        if ticket.recursive || ticket.provider_id != source {
            return Err("file offer is not from the sending endpoint"
                .to_owned()
                .into());
        }
        let host = self.shared.host().map_err(|error| error.to_string())?;
        let source_device = host
            .device_manager()
            .get(source.clone())
            .map_err(|_| {
                ChannelError::new(
                    mist_sdk::ChannelErrorCode::Rejected,
                    "file offer from an unpaired device",
                )
            })?
            .device;
        let event = FileOffer {
            source_endpoint_id: source,
            source_device,
            id: offer.id,
            name: offer.name,
            size: offer.size,
            ticket: offer.ticket,
        };
        self.shared
            .offers_by_id
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(event.id.clone(), event.clone());
        let _ = self.shared.offers.send(event);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mist_ext_blobs::{BlobError, BlobTicketInfo, ReplicaNode};

    #[derive(Debug)]
    struct DummyBlobs {
        recursive: bool,
    }

    #[async_trait]
    impl BlobService for DummyBlobs {
        async fn import_file(&self, _path: PathBuf) -> Result<LeasedBlob, BlobError> {
            Err(BlobError::NotAttached)
        }
        async fn download(&self, _provider: &str, _hash: &str) -> Result<(), BlobError> {
            Err(BlobError::NotAttached)
        }
        async fn export(
            &self,
            _hash: &str,
            _directory: PathBuf,
            _file_name: &str,
        ) -> Result<PathBuf, BlobError> {
            Err(BlobError::NotAttached)
        }
        async fn export_unique(
            &self,
            _hash: &str,
            _directory: PathBuf,
            _file_name: &str,
        ) -> Result<PathBuf, BlobError> {
            Err(BlobError::NotAttached)
        }
        fn inspect_ticket(&self, ticket: &str) -> Result<BlobTicketInfo, BlobError> {
            Ok(BlobTicketInfo {
                provider_id: "peer".to_owned(),
                hash: ticket.to_owned(),
                recursive: self.recursive,
            })
        }
        fn hash_raw(&self, _hash: &str) -> Result<Vec<u8>, BlobError> {
            Ok(vec![0_u8; 32])
        }
        async fn blob_size(&self, _hash: &str) -> Result<u64, BlobError> {
            Err(BlobError::NotAttached)
        }
        fn authorize(&self, _endpoint_id: &str, _hash: &str) {}
        fn release(&self, _lease_id: u64) {}
        fn ticket(&self, _hash: &str) -> Result<String, BlobError> {
            Err(BlobError::NotAttached)
        }
        async fn open_replica_node(
            &self,
            _endpoint: iroh::Endpoint,
            _docs_directory: Option<PathBuf>,
        ) -> Result<Arc<dyn ReplicaNode>, BlobError> {
            Err(BlobError::NotAttached)
        }
        async fn shutdown(&self) -> Result<(), BlobError> {
            Ok(())
        }
    }

    fn offer(size: u64, ticket: &str) -> wire::FileOffer {
        wire::FileOffer {
            id: "id".to_owned(),
            name: "file.bin".to_owned(),
            size,
            ticket: ticket.to_owned(),
        }
    }

    #[test]
    fn decode_offer_rejects_oversized_and_recursive_tickets() {
        let blobs: Arc<dyn BlobService> = Arc::new(DummyBlobs { recursive: false });
        let decoded = decode_offer(offer(10, "ticket"), &blobs).unwrap();
        assert_eq!(decoded.size, 10);
        let error = decode_offer(offer(MAX_FILE_BYTES + 1, "ticket"), &blobs).unwrap_err();
        assert!(matches!(error, TransferError::TooLarge));
        let recursive: Arc<dyn BlobService> = Arc::new(DummyBlobs { recursive: true });
        assert!(decode_offer(offer(10, "ticket"), &recursive).is_err());
    }
}

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();
