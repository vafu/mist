#![allow(clippy::missing_errors_doc)]
#![allow(clippy::unused_self)]
//! Bidirectional clipboard extension for Mist.
//!
//! Text travels inline; binary payloads are imported as blobs and fetched by
//! peers over `iroh-blobs`. Echo suppression lives here because the core
//! outbox is generic.

use std::collections::VecDeque;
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

/// Clipboard content shared between Mist devices.
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClipboardContent {
    Text { text: String },
    Blob { mime_type: String, path: String },
}

/// Clipboard content received from an authenticated peer.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReceivedClipboard {
    pub source_endpoint_id: String,
    pub source_device: DeviceInfo,
    pub content: ClipboardContent,
    pub sha256: String,
}

/// Failure while sending or receiving clipboard content.
#[cfg_attr(feature = "ffi", derive(uniffi::Error))]
#[derive(Debug, Error)]
pub enum ClipboardError {
    #[error("invalid endpoint ID: {reason}")]
    InvalidEndpointId { reason: String },
    #[error("unknown paired device {endpoint_id}")]
    UnknownDevice { endpoint_id: String },
    #[error("no device is selected")]
    NoSelectedDevices,
    #[error("device {endpoint_id} is disconnected")]
    Disconnected { endpoint_id: String },
    #[error("clipboard content is too large")]
    TooLarge,
    #[error("clipboard content is empty")]
    Empty,
    #[error("unsupported clipboard MIME type: {mime_type}")]
    UnsupportedContent { mime_type: String },
    #[error("clipboard blob is not readable: {reason}")]
    Unreadable { reason: String },
    #[error("clipboard transport failed: {reason}")]
    Transport { reason: String },
    #[error("the Mist clipboard stream is closed")]
    Closed,
    #[error("clipboard executor failed: {reason}")]
    Executor { reason: String },
    #[error("clipboard subscriber missed {count} events")]
    Lagged { count: u64 },
}

/// Event-driven stream of clipboard content from peers.
#[async_trait]
pub trait ClipboardEventStream: Send + Sync + Debug {
    async fn next(&self) -> Result<ReceivedClipboard, ClipboardError>;
}

/// Sends and receives clipboard content.
#[async_trait]
pub trait Clipboard: Send + Sync + Debug {
    async fn push(
        &self,
        content: ClipboardContent,
        targets: Vec<String>,
    ) -> Result<(), ClipboardError>;

    fn subscribe(&self) -> Arc<dyn ClipboardEventStream>;
}

const CHANNEL: &str = "clipboard";
const MAX_CLIPBOARD_TEXT_BYTES: usize = 48 * 1024;
const MAX_CLIPBOARD_MIME_LENGTH: usize = 255;
const MAX_CLIPBOARD_BLOB_BYTES: u64 = 32 * 1024 * 1024;
const MAX_RECENT_ECHOES: usize = 128;
const MAX_ACTIVE_LEASES: usize = 64;

/// Extension implementation attached to a Mist runtime.
#[derive(Debug)]
pub struct ClipboardExtension {
    shared: Arc<Shared>,
    channel: Arc<ClipboardService>,
}

impl ClipboardExtension {
    #[must_use]
    pub fn new(blobs: Arc<dyn BlobService>, download_directory: PathBuf) -> Arc<Self> {
        let shared = Arc::new(Shared::new(blobs, download_directory));
        let channel = Arc::new(ClipboardService {
            shared: Arc::clone(&shared),
        });
        Arc::new(Self { shared, channel })
    }

    #[must_use]
    pub fn clipboard(&self) -> Arc<dyn Clipboard> {
        self.channel.clone()
    }
}

#[async_trait]
impl Extension for ClipboardExtension {
    fn descriptor(&self) -> mist_sdk::ExtensionDescriptor {
        mist_sdk::ExtensionDescriptor {
            id: "clipboard".to_owned(),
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
        let handler: Arc<dyn ChannelHandler> = Arc::new(ClipboardHandler {
            shared: Arc::clone(&self.shared),
        });
        host.attach_channel(CHANNEL.to_owned(), handler)
    }

    async fn shutdown(&self) -> Result<(), mist_sdk::HostError> {
        self.shared.release_all_leases();
        Ok(())
    }
}

#[derive(Debug)]
struct Shared {
    host: Mutex<Option<Arc<dyn Host>>>,
    blobs: Arc<dyn BlobService>,
    download_directory: PathBuf,
    events: broadcast::Sender<ReceivedClipboard>,
    recent: Mutex<VecDeque<[u8; 32]>>,
    leases: Mutex<Vec<LeasedBlob>>,
}

impl Shared {
    fn new(blobs: Arc<dyn BlobService>, download_directory: PathBuf) -> Self {
        let (events, _) = broadcast::channel(64);
        Self {
            host: Mutex::new(None),
            blobs,
            download_directory,
            events,
            recent: Mutex::new(VecDeque::new()),
            leases: Mutex::new(Vec::new()),
        }
    }

    fn host(&self) -> Result<Arc<dyn Host>, ClipboardError> {
        self.host
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| ClipboardError::Transport {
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

    fn remember_received(&self, fingerprint: [u8; 32]) {
        let mut recent = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        if recent.len() >= MAX_RECENT_ECHOES {
            recent.pop_front();
        }
        if !recent.contains(&fingerprint) {
            recent.push_back(fingerprint);
        }
    }

    fn suppress_echo(&self, fingerprint: [u8; 32]) -> bool {
        let mut recent = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        match recent.iter().position(|entry| *entry == fingerprint) {
            Some(index) => {
                recent.remove(index);
                true
            }
            None => false,
        }
    }

    fn resolve_targets(
        &self,
        host: &Arc<dyn Host>,
        targets: Vec<String>,
    ) -> Result<Vec<String>, ClipboardError> {
        let devices = host.device_manager().list();
        if targets.is_empty() {
            let selected = devices
                .into_iter()
                .filter(|device| device.selected)
                .map(|device| device.endpoint_id)
                .collect::<Vec<_>>();
            if selected.is_empty() {
                return Err(ClipboardError::NoSelectedDevices);
            }
            return Ok(selected);
        }
        for target in &targets {
            if !devices.iter().any(|device| &device.endpoint_id == target) {
                return Err(ClipboardError::UnknownDevice {
                    endpoint_id: target.clone(),
                });
            }
        }
        Ok(targets)
    }
}

#[derive(Debug)]
struct ClipboardService {
    shared: Arc<Shared>,
}

fn validate_mime_type(mime_type: &str) -> Result<(), ClipboardError> {
    if mime_type.is_empty()
        || mime_type.len() > MAX_CLIPBOARD_MIME_LENGTH
        || mime_type.trim() != mime_type
        || !mime_type.contains('/')
        || mime_type.chars().any(char::is_control)
    {
        return Err(ClipboardError::UnsupportedContent {
            mime_type: mime_type.to_owned(),
        });
    }
    Ok(())
}

fn text_fingerprint(text: &str) -> [u8; 32] {
    // Simple deterministic fingerprint used only for echo suppression.
    let mut out = [0_u8; 32];
    out[..8].copy_from_slice(&(text.len() as u64).to_le_bytes());
    for (index, byte) in text.as_bytes().iter().enumerate() {
        let slot = 8 + (index % 24);
        out[slot] = out[slot].wrapping_mul(31).wrapping_add(*byte);
    }
    out
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn encode_clipboard_text(
    mime_type: &str,
    text: &str,
) -> Result<wire::ClipboardItem, ClipboardError> {
    validate_mime_type(mime_type)?;
    if text.is_empty() {
        return Err(ClipboardError::Empty);
    }
    if text.len() > MAX_CLIPBOARD_TEXT_BYTES {
        return Err(ClipboardError::TooLarge);
    }
    Ok(wire::ClipboardItem {
        mime_type: mime_type.to_owned(),
        payload: Some(wire::clipboard_item::Payload::Text(wire::ClipboardText {
            text: text.to_owned(),
        })),
    })
}

fn encode_clipboard_blob(
    mime_type: &str,
    size: u64,
    hash_bytes: &[u8],
    ticket: &str,
) -> Result<wire::ClipboardItem, ClipboardError> {
    validate_mime_type(mime_type)?;
    Ok(wire::ClipboardItem {
        mime_type: mime_type.to_owned(),
        payload: Some(wire::clipboard_item::Payload::Blob(wire::ClipboardBlob {
            size,
            sha256: hash_bytes.to_vec(),
            ticket: ticket.to_owned(),
        })),
    })
}

#[async_trait]
impl Clipboard for ClipboardService {
    async fn push(
        &self,
        content: ClipboardContent,
        targets: Vec<String>,
    ) -> Result<(), ClipboardError> {
        let host = self.shared.host()?;
        let (item, fingerprint, lease) = match &content {
            ClipboardContent::Text { text } => {
                if text.is_empty() {
                    return Err(ClipboardError::Empty);
                }
                let item = encode_clipboard_text("text/plain;charset=utf-8", text)?;
                (item, text_fingerprint(text), None)
            }
            ClipboardContent::Blob { mime_type, path } => {
                validate_mime_type(mime_type)?;
                let size = std::fs::metadata(path)
                    .map_err(|error| ClipboardError::Unreadable {
                        reason: error.to_string(),
                    })?
                    .len();
                if size > MAX_CLIPBOARD_BLOB_BYTES {
                    return Err(ClipboardError::TooLarge);
                }
                if size == 0 {
                    return Err(ClipboardError::Empty);
                }
                let blob = self
                    .shared
                    .blobs
                    .import_file(PathBuf::from(path))
                    .await
                    .map_err(|error| ClipboardError::Unreadable {
                        reason: error.to_string(),
                    })?;
                let hash_bytes = self.shared.blobs.hash_raw(&blob.hash).map_err(|error| {
                    ClipboardError::Unreadable {
                        reason: error.to_string(),
                    }
                })?;
                let fingerprint: [u8; 32] =
                    hash_bytes.clone().try_into().map_err(|bytes: Vec<u8>| {
                        ClipboardError::Unreadable {
                            reason: format!("blob hash has {} bytes, expected 32", bytes.len()),
                        }
                    })?;
                let item = encode_clipboard_blob(mime_type, size, &hash_bytes, &blob.ticket)?;
                (item, fingerprint, Some(blob))
            }
        };
        if self.shared.suppress_echo(fingerprint) {
            return Ok(());
        }
        let targets = self.shared.resolve_targets(&host, targets)?;
        if let Some(blob) = lease.as_ref() {
            for target in &targets {
                self.shared.blobs.authorize(target, &blob.hash);
            }
            self.shared.keep_lease(blob.clone());
        }
        let bytes = item.encode_to_vec();
        for target in targets {
            host.send(target, CHANNEL.to_owned(), bytes.clone(), None)
                .await
                .map_err(|error| ClipboardError::Transport {
                    reason: error.to_string(),
                })?;
        }
        Ok(())
    }

    fn subscribe(&self) -> Arc<dyn ClipboardEventStream> {
        Arc::new(ClipboardStream {
            receiver: Arc::new(AsyncMutex::new(self.shared.events.subscribe())),
        })
    }
}

#[derive(Debug)]
struct ClipboardStream {
    receiver: Arc<AsyncMutex<broadcast::Receiver<ReceivedClipboard>>>,
}

#[async_trait]
impl ClipboardEventStream for ClipboardStream {
    async fn next(&self) -> Result<ReceivedClipboard, ClipboardError> {
        self.receiver
            .lock()
            .await
            .recv()
            .await
            .map_err(|error| match error {
                broadcast::error::RecvError::Closed => ClipboardError::Closed,
                broadcast::error::RecvError::Lagged(count) => ClipboardError::Lagged { count },
            })
    }
}

#[derive(Debug)]
struct ClipboardHandler {
    shared: Arc<Shared>,
}

#[async_trait]
impl ChannelHandler for ClipboardHandler {
    async fn handle_frame(&self, source: String, payload: Vec<u8>) -> Result<(), ChannelError> {
        let item =
            wire::ClipboardItem::decode(payload.as_slice()).map_err(|error| error.to_string())?;
        let host = self.shared.host().map_err(|error| error.to_string())?;
        let source_device = host
            .device_manager()
            .get(source.clone())
            .map_err(|_| {
                ChannelError::new(
                    mist_sdk::ChannelErrorCode::Rejected,
                    "unpaired clipboard source",
                )
            })?
            .device;
        validate_mime_type(&item.mime_type).map_err(|error| error.to_string())?;
        let (content, content_id) = match item.payload {
            Some(wire::clipboard_item::Payload::Text(text)) => {
                if !item.mime_type.starts_with("text/plain")
                    || text.text.is_empty()
                    || text.text.len() > MAX_CLIPBOARD_TEXT_BYTES
                {
                    return Err("invalid clipboard text".to_owned().into());
                }
                let fingerprint = text_fingerprint(&text.text);
                (ClipboardContent::Text { text: text.text }, fingerprint)
            }
            Some(wire::clipboard_item::Payload::Blob(blob)) => {
                if blob.size == 0 || blob.size > MAX_CLIPBOARD_BLOB_BYTES {
                    return Err(ChannelError::new(
                        mist_sdk::ChannelErrorCode::InvalidRequest,
                        "clipboard blob size is out of bounds",
                    ));
                }
                let ticket = self
                    .shared
                    .blobs
                    .inspect_ticket(&blob.ticket)
                    .map_err(|error| error.to_string())?;
                if ticket.recursive || ticket.provider_id != source {
                    return Err("invalid clipboard blob ticket".to_owned().into());
                }
                let hash_bytes = self
                    .shared
                    .blobs
                    .hash_raw(&ticket.hash)
                    .map_err(|error| error.to_string())?;
                if hash_bytes != blob.sha256 {
                    return Err("invalid clipboard blob ticket".to_owned().into());
                }
                self.shared
                    .blobs
                    .download(&source, &ticket.hash)
                    .await
                    .map_err(|error| error.to_string())?;
                let actual = self
                    .shared
                    .blobs
                    .blob_size(&ticket.hash)
                    .await
                    .map_err(|error| error.to_string())?;
                if actual != blob.size || actual > MAX_CLIPBOARD_BLOB_BYTES {
                    return Err(ChannelError::new(
                        mist_sdk::ChannelErrorCode::InvalidRequest,
                        "clipboard blob size mismatch",
                    ));
                }
                let path = self
                    .shared
                    .blobs
                    .export(
                        &ticket.hash,
                        self.shared.download_directory.clone(),
                        &format!("{}.blob", ticket.hash),
                    )
                    .await
                    .map_err(|error| error.to_string())?;
                let content_id: [u8; 32] = hash_bytes.try_into().map_err(|_| {
                    ChannelError::new(
                        mist_sdk::ChannelErrorCode::Internal,
                        "clipboard hash length mismatch",
                    )
                })?;
                (
                    ClipboardContent::Blob {
                        mime_type: item.mime_type,
                        path: path.to_string_lossy().into_owned(),
                    },
                    content_id,
                )
            }
            None => return Err("empty clipboard payload".to_owned().into()),
        };
        self.shared.remember_received(content_id);
        let _ = self.shared.events.send(ReceivedClipboard {
            source_endpoint_id: source,
            source_device,
            content,
            sha256: hex(&content_id),
        });
        Ok(())
    }
}

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();
