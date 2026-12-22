#![allow(clippy::missing_errors_doc)]
//! Shared content-addressed blob storage and transfer for Mist extensions.
//!
//! This extension owns the single `iroh-blobs` store used by every feature
//! extension. It serves `iroh_blobs::ALPN` on the runtime endpoint and
//! authorizes one hash per paired peer when another extension shares a file.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Debug;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use async_trait::async_trait;
use iroh::endpoint::Connection;
use iroh::{EndpointAddr, EndpointId};
use iroh_blobs::api::TempTag;
use iroh_blobs::api::blobs::AddPathOptions;
use iroh_blobs::api::blobs::ImportMode;
use iroh_blobs::api::downloader::Downloader;
use iroh_blobs::provider::events::{
    AbortReason, ConnectMode, EventMask, EventSender, ObserveMode, ProviderMessage, RequestMode,
};
use iroh_blobs::store::fs::FsStore;
use iroh_blobs::{BlobFormat, Hash};
#[cfg(feature = "replica")]
use iroh_replica::iroh_backend::IrohNode;
#[cfg(feature = "replica")]
use iroh_replica::{Replica, VaultId, VaultTicket};
use mist_sdk::{Extension, Host, HostError, ProtocolHandler};
use thiserror::Error;

/// Failure while reading, sharing, or receiving a blob.
#[derive(Debug, Error)]
pub enum BlobError {
    #[error("blob path is empty")]
    EmptyPath,
    #[error("blob path is not a regular file: {path}")]
    NotAFile { path: String },
    #[error("blob is empty: {path}")]
    Empty { path: String },
    #[error("blob name is invalid")]
    InvalidName,
    #[error("invalid blob hash: {reason}")]
    InvalidHash { reason: String },
    #[error("invalid endpoint ID: {reason}")]
    InvalidEndpointId { reason: String },
    #[error("blob storage failed: {reason}")]
    Storage { reason: String },
    #[error("blob transfer failed: {reason}")]
    Transport { reason: String },
    #[error("blob destination is not writable: {reason}")]
    Destination { reason: String },
    #[error("the blob extension is not attached")]
    NotAttached,
}

/// Neutral metadata for one blob ticket.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BlobTicketInfo {
    pub provider_id: String,
    pub hash: String,
    pub recursive: bool,
}

/// One imported blob protected for the lifetime of a share.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LeasedBlob {
    pub lease_id: u64,
    pub hash: String,
    pub ticket: String,
}

/// Shared blob service used by feature extensions.
#[async_trait]
pub trait BlobService: Send + Sync + Debug {
    /// Imports one regular file and returns its hash and a temporary lease.
    async fn import_file(&self, path: PathBuf) -> Result<LeasedBlob, BlobError>;

    /// Downloads one blob from `provider`, resuming any existing partial data.
    async fn download(&self, provider: &str, hash: &str) -> Result<(), BlobError>;

    /// Writes a completed blob to `directory/file_name` and returns its path.
    async fn export(
        &self,
        hash: &str,
        directory: PathBuf,
        file_name: &str,
    ) -> Result<PathBuf, BlobError>;

    /// Writes a completed blob to a non-overwriting path derived from
    /// `directory/file_name`.
    async fn export_unique(
        &self,
        hash: &str,
        directory: PathBuf,
        file_name: &str,
    ) -> Result<PathBuf, BlobError>;

    /// Parses a blob ticket into neutral provider/hash metadata.
    fn inspect_ticket(&self, ticket: &str) -> Result<BlobTicketInfo, BlobError>;

    /// Returns the raw 32-byte hash for a hex hash string.
    fn hash_raw(&self, hash: &str) -> Result<Vec<u8>, BlobError>;

    /// Returns the complete size in bytes for `hash`.
    async fn blob_size(&self, hash: &str) -> Result<u64, BlobError>;

    /// Grants one peer access to one offered hash.
    fn authorize(&self, endpoint_id: &str, hash: &str);

    /// Drops one temporary lease so the blob may be garbage collected.
    fn release(&self, lease_id: u64);

    /// Returns the Iroh blobs ticket for one hash.
    fn ticket(&self, hash: &str) -> Result<String, BlobError>;

    /// Opens an `iroh-replica` node over this blob store and `endpoint`.
    ///
    /// This is the narrow replica seam: callers get a [`ReplicaNode`] handle
    /// without depending on `iroh_blobs` store internals.
    #[cfg(feature = "replica")]
    async fn open_replica_node(
        &self,
        endpoint: iroh::Endpoint,
        docs_directory: Option<PathBuf>,
    ) -> Result<Arc<dyn ReplicaNode>, BlobError>;

    /// Stops background storage tasks.
    async fn shutdown(&self) -> Result<(), BlobError>;
}

/// Narrow replica-node contract opened over the shared blob store.
#[cfg(feature = "replica")]
#[async_trait]
pub trait ReplicaNode: Send + Sync + Debug {
    /// ALPN protocols served by this replica node.
    fn alpns(&self) -> Vec<&'static [u8]>;

    /// Serves one incoming connection for one of [`ReplicaNode::alpns`].
    async fn accept(&self, connection: iroh::endpoint::Connection);

    /// Creates a new vault namespace.
    async fn create_vault(&self) -> Result<Arc<dyn Replica>, BlobError>;

    /// Opens an existing local vault namespace.
    async fn open_vault(&self, vault_id: VaultId) -> Result<Arc<dyn Replica>, BlobError>;

    /// Joins a remote vault from a ticket.
    async fn join_vault(&self, ticket: VaultTicket) -> Result<Arc<dyn Replica>, BlobError>;

    /// Stops replica storage/protocol tasks.
    async fn shutdown(&self) -> Result<(), BlobError>;
}

#[cfg(feature = "replica")]
#[derive(Debug)]
struct IrohReplicaNode {
    node: Arc<IrohNode>,
}

#[cfg(feature = "replica")]
#[async_trait]
impl ReplicaNode for IrohReplicaNode {
    fn alpns(&self) -> Vec<&'static [u8]> {
        IrohNode::alpns().to_vec()
    }

    async fn accept(&self, connection: iroh::endpoint::Connection) {
        let _ = self.node.protocols().accept(connection).await;
    }

    async fn create_vault(&self) -> Result<Arc<dyn Replica>, BlobError> {
        self.node
            .create_vault()
            .await
            .map(|replica| Arc::new(replica) as Arc<dyn Replica>)
            .map_err(|error| BlobError::Storage {
                reason: error.to_string(),
            })
    }

    async fn open_vault(&self, vault_id: VaultId) -> Result<Arc<dyn Replica>, BlobError> {
        self.node
            .open_vault(&vault_id)
            .await
            .map(|replica| Arc::new(replica) as Arc<dyn Replica>)
            .map_err(|error| BlobError::Storage {
                reason: error.to_string(),
            })
    }

    async fn join_vault(&self, ticket: VaultTicket) -> Result<Arc<dyn Replica>, BlobError> {
        self.node
            .join_vault(&ticket)
            .await
            .map(|replica| Arc::new(replica) as Arc<dyn Replica>)
            .map_err(|error| BlobError::Storage {
                reason: error.to_string(),
            })
    }

    async fn shutdown(&self) -> Result<(), BlobError> {
        self.node
            .shutdown()
            .await
            .map_err(|error| BlobError::Storage {
                reason: error.to_string(),
            })
    }
}

const MAX_AUTHORIZATIONS: usize = 1024;

#[derive(Debug, Default)]
struct AuthorizationState {
    entries: HashSet<(EndpointId, Hash)>,
    order: VecDeque<(EndpointId, Hash)>,
}

/// Hashes offered to peers, bounded to the most recent entries.
#[derive(Clone, Debug, Default)]
struct ShareAuthorization {
    state: Arc<Mutex<AuthorizationState>>,
}

impl ShareAuthorization {
    fn allow(&self, endpoint_id: EndpointId, hash: Hash) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = (endpoint_id, hash);
        if state.entries.insert(entry) {
            state.order.push_back(entry);
        }
        while state.entries.len() > MAX_AUTHORIZATIONS {
            let Some(oldest) = state.order.pop_front() else {
                break;
            };
            state.entries.remove(&oldest);
        }
    }

    fn allows(&self, endpoint_id: EndpointId, hash: Hash) -> bool {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entries
            .contains(&(endpoint_id, hash))
    }

    fn revoke_hash(&self, hash: Hash) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.entries.retain(|(_, existing)| *existing != hash);
        state.order.retain(|(_, existing)| *existing != hash);
    }

    fn clear(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.entries.clear();
        state.order.clear();
    }
}

#[derive(Debug)]
struct LoadedStore {
    store: FsStore,
    downloader: Downloader,
    authorization: ShareAuthorization,
    endpoint_addr: EndpointAddr,
    leases: Mutex<HashMap<u64, (Hash, TempTag)>>,
    next_lease: AtomicU64,
}

/// Extension that owns the shared blob store.
#[derive(Debug)]
pub struct BlobsExtension {
    data_directory: PathBuf,
    service: Arc<BlobsService>,
}

impl BlobsExtension {
    /// Creates the extension storing blobs below `data_directory`.
    #[must_use]
    pub fn new(data_directory: impl Into<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            data_directory: data_directory.into(),
            service: Arc::new(BlobsService {
                loaded: RwLock::new(None),
            }),
        })
    }

    /// Returns the shared blob service once the extension is attached.
    #[must_use]
    pub fn service(&self) -> Arc<dyn BlobService> {
        self.service.clone()
    }
}

#[async_trait]
impl Extension for BlobsExtension {
    fn descriptor(&self) -> mist_sdk::ExtensionDescriptor {
        mist_sdk::ExtensionDescriptor {
            id: "blobs".to_owned(),
            version: "1".to_owned(),
            channels: Vec::new(),
            protocols: vec![iroh_blobs::ALPN.to_vec()],
        }
    }

    async fn attach(&self, host: Arc<dyn Host>) -> Result<(), HostError> {
        let transport = host
            .iroh_transport()
            .ok_or_else(|| HostError::Other("Iroh transport is unavailable".to_owned()))?;
        let endpoint = transport.endpoint();
        let store = FsStore::load(&self.data_directory)
            .await
            .map_err(|error| HostError::Other(format!("failed to open blob store: {error}")))?;
        let downloader = Downloader::new(store.as_ref(), &endpoint);
        let loaded = Arc::new(LoadedStore {
            store,
            downloader,
            authorization: ShareAuthorization::default(),
            endpoint_addr: endpoint.addr(),
            leases: Mutex::new(HashMap::new()),
            next_lease: AtomicU64::new(1),
        });
        *self
            .service
            .loaded
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&loaded));
        let handler: Arc<dyn ProtocolHandler> = Arc::new(BlobsProtocol { loaded });
        transport.attach_protocol(iroh_blobs::ALPN.to_vec(), handler)
    }

    async fn shutdown(&self) -> Result<(), HostError> {
        let loaded = self
            .service
            .loaded
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(loaded) = loaded {
            loaded.authorization.clear();
            loaded
                .leases
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
            loaded
                .store
                .shutdown()
                .await
                .map_err(|error| HostError::Other(format!("failed to stop blob store: {error}")))?;
        }
        Ok(())
    }
}

#[derive(Debug)]
struct BlobsService {
    loaded: RwLock<Option<Arc<LoadedStore>>>,
}

impl BlobsService {
    fn loaded(&self) -> Result<Arc<LoadedStore>, BlobError> {
        self.loaded
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or(BlobError::NotAttached)
    }
}

#[derive(Debug)]
struct BlobsProtocol {
    loaded: Arc<LoadedStore>,
}

#[async_trait]
impl ProtocolHandler for BlobsProtocol {
    async fn handle_connection(&self, connection: Connection) {
        let events = authorized_events(self.loaded.authorization.clone());
        iroh_blobs::provider::handle_connection(
            connection,
            self.loaded.store.clone().into(),
            events,
        )
        .await;
    }
}

#[async_trait]
impl BlobService for BlobsService {
    async fn import_file(&self, path: PathBuf) -> Result<LeasedBlob, BlobError> {
        let loaded = self.loaded()?;
        validate_file(&path)?;
        let absolute = std::path::absolute(&path).map_err(|error| BlobError::Storage {
            reason: error.to_string(),
        })?;
        let tag: TempTag = loaded
            .store
            .add_path_with_opts(AddPathOptions {
                path: absolute,
                format: BlobFormat::Raw,
                mode: ImportMode::Copy,
            })
            .temp_tag()
            .await
            .map_err(|error| BlobError::Storage {
                reason: error.to_string(),
            })?;
        let hash = tag.hash();
        let lease_id = loaded.next_lease.fetch_add(1, Ordering::Relaxed);
        loaded
            .leases
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(lease_id, (hash, tag));
        let ticket = iroh_blobs::ticket::BlobTicket::new(
            loaded.endpoint_addr.clone(),
            hash,
            BlobFormat::Raw,
        );
        Ok(LeasedBlob {
            lease_id,
            hash: hash.to_hex(),
            ticket: ticket.to_string(),
        })
    }

    async fn download(&self, provider: &str, hash: &str) -> Result<(), BlobError> {
        let loaded = self.loaded()?;
        let provider =
            EndpointId::from_str(provider).map_err(|error| BlobError::InvalidEndpointId {
                reason: error.to_string(),
            })?;
        let hash = Hash::from_str(hash).map_err(|error| BlobError::InvalidHash {
            reason: error.to_string(),
        })?;
        loaded
            .downloader
            .download(hash, [provider])
            .await
            .map_err(|error| BlobError::Transport {
                reason: error.to_string(),
            })
    }

    async fn export(
        &self,
        hash: &str,
        destination: PathBuf,
        file_name: &str,
    ) -> Result<PathBuf, BlobError> {
        let loaded = self.loaded()?;
        let hash = Hash::from_str(hash).map_err(|error| BlobError::InvalidHash {
            reason: error.to_string(),
        })?;
        let file_name = safe_file_name(file_name)?;
        tokio::fs::create_dir_all(&destination)
            .await
            .map_err(|error| BlobError::Destination {
                reason: error.to_string(),
            })?;
        let target = destination.join(file_name);
        loaded
            .store
            .export(hash, &target)
            .await
            .map_err(|error| BlobError::Destination {
                reason: error.to_string(),
            })?;
        Ok(target)
    }

    async fn export_unique(
        &self,
        hash: &str,
        destination: PathBuf,
        file_name: &str,
    ) -> Result<PathBuf, BlobError> {
        safe_file_name(file_name)?;
        tokio::fs::create_dir_all(&destination)
            .await
            .map_err(|error| BlobError::Destination {
                reason: error.to_string(),
            })?;
        for counter in 0_u32..10_000 {
            let candidate = if counter == 0 {
                file_name.to_owned()
            } else {
                format!("{file_name}-{counter}")
            };
            let target = destination.join(&candidate);
            if tokio::fs::try_exists(&target).await.unwrap_or(false) {
                continue;
            }
            return self.export(hash, destination, &candidate).await;
        }
        Err(BlobError::Destination {
            reason: "could not find a free destination file name".to_owned(),
        })
    }

    fn inspect_ticket(&self, ticket: &str) -> Result<BlobTicketInfo, BlobError> {
        let ticket = iroh_blobs::ticket::BlobTicket::from_str(ticket).map_err(|_| {
            BlobError::InvalidHash {
                reason: "invalid blob ticket".to_owned(),
            }
        })?;
        Ok(BlobTicketInfo {
            provider_id: ticket.addr().id.to_string(),
            hash: ticket.hash().to_hex(),
            recursive: ticket.recursive(),
        })
    }

    fn hash_raw(&self, hash: &str) -> Result<Vec<u8>, BlobError> {
        let hash = Hash::from_str(hash).map_err(|error| BlobError::InvalidHash {
            reason: error.to_string(),
        })?;
        Ok(hash.as_bytes().to_vec())
    }

    async fn blob_size(&self, hash: &str) -> Result<u64, BlobError> {
        let loaded = self.loaded()?;
        let hash = Hash::from_str(hash).map_err(|error| BlobError::InvalidHash {
            reason: error.to_string(),
        })?;
        let store: iroh_blobs::api::Store = loaded.store.clone().into();
        match store
            .blobs()
            .status(hash)
            .await
            .map_err(|error| BlobError::Storage {
                reason: error.to_string(),
            })? {
            iroh_blobs::api::blobs::BlobStatus::Complete { size } => Ok(size),
            _ => Err(BlobError::Storage {
                reason: "blob is not completely stored".to_owned(),
            }),
        }
    }

    fn authorize(&self, endpoint_id: &str, hash: &str) {
        let Ok(loaded) = self.loaded() else {
            return;
        };
        if let (Ok(endpoint_id), Ok(hash)) =
            (EndpointId::from_str(endpoint_id), Hash::from_str(hash))
        {
            loaded.authorization.allow(endpoint_id, hash);
        }
    }

    fn release(&self, lease_id: u64) {
        let Ok(loaded) = self.loaded() else {
            return;
        };
        let removed = loaded
            .leases
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&lease_id);
        if let Some((hash, _)) = removed {
            loaded.authorization.revoke_hash(hash);
        }
    }

    fn ticket(&self, hash: &str) -> Result<String, BlobError> {
        let loaded = self.loaded()?;
        let hash = Hash::from_str(hash).map_err(|error| BlobError::InvalidHash {
            reason: error.to_string(),
        })?;
        Ok(
            iroh_blobs::ticket::BlobTicket::new(
                loaded.endpoint_addr.clone(),
                hash,
                BlobFormat::Raw,
            )
            .to_string(),
        )
    }

    #[cfg(feature = "replica")]
    async fn open_replica_node(
        &self,
        endpoint: iroh::Endpoint,
        docs_directory: Option<PathBuf>,
    ) -> Result<Arc<dyn ReplicaNode>, BlobError> {
        let loaded = self.loaded()?;
        let store: iroh_blobs::api::Store = loaded.store.clone().into();
        let node = IrohNode::new(endpoint, store, docs_directory)
            .await
            .map_err(|error| BlobError::Storage {
                reason: format!("failed to open replica node: {error}"),
            })?;
        Ok(Arc::new(IrohReplicaNode {
            node: Arc::new(node),
        }))
    }

    async fn shutdown(&self) -> Result<(), BlobError> {
        let loaded = self
            .loaded
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(loaded) = loaded {
            loaded.authorization.clear();
            loaded
                .leases
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
            loaded
                .store
                .shutdown()
                .await
                .map_err(|error| BlobError::Storage {
                    reason: error.to_string(),
                })?;
        }
        Ok(())
    }
}

fn authorized_events(authorization: ShareAuthorization) -> EventSender {
    let mask = EventMask {
        connected: ConnectMode::Notify,
        get: RequestMode::Intercept,
        get_many: RequestMode::Disabled,
        observe: ObserveMode::Intercept,
        ..EventMask::DEFAULT
    };
    let (events, mut receiver) = EventSender::channel(64, mask);
    let peers: Arc<Mutex<HashMap<u64, EndpointId>>> = Arc::new(Mutex::new(HashMap::new()));
    n0_future::task::spawn(async move {
        while let Some(message) = receiver.recv().await {
            match message {
                ProviderMessage::ClientConnectedNotify(message) => {
                    let Some(endpoint_id) = message.endpoint_id else {
                        continue;
                    };
                    peers
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .insert(message.connection_id, endpoint_id);
                }
                ProviderMessage::ConnectionClosed(message) => {
                    peers
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&message.connection_id);
                }
                ProviderMessage::GetRequestReceived(message) => {
                    let endpoint_id = peers
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .get(&message.connection_id)
                        .copied();
                    let allowed = message.request.ranges.is_blob()
                        && endpoint_id.is_some_and(|endpoint_id| {
                            authorization.allows(endpoint_id, message.request.hash)
                        });
                    let _ = message
                        .tx
                        .send(if allowed {
                            Ok(())
                        } else {
                            Err(AbortReason::Permission)
                        })
                        .await;
                }
                ProviderMessage::ObserveRequestReceived(message) => {
                    let endpoint_id = peers
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .get(&message.connection_id)
                        .copied();
                    let allowed = endpoint_id.is_some_and(|endpoint_id| {
                        authorization.allows(endpoint_id, message.request.hash)
                    });
                    let _ = message
                        .tx
                        .send(if allowed {
                            Ok(())
                        } else {
                            Err(AbortReason::Permission)
                        })
                        .await;
                }
                _ => {}
            }
        }
    });
    events
}

fn validate_file(path: &Path) -> Result<(), BlobError> {
    if path.as_os_str().is_empty() {
        return Err(BlobError::EmptyPath);
    }
    let metadata = std::fs::metadata(path).map_err(|error| BlobError::NotAFile {
        path: format!("{}: {error}", path.display()),
    })?;
    if !metadata.is_file() {
        return Err(BlobError::NotAFile {
            path: path.display().to_string(),
        });
    }
    if metadata.len() == 0 {
        return Err(BlobError::Empty {
            path: path.display().to_string(),
        });
    }
    Ok(())
}

fn safe_file_name(name: &str) -> Result<String, BlobError> {
    let candidate = Path::new(name);
    if candidate.file_name().and_then(|name| name.to_str()) != Some(name)
        || name == "."
        || name == ".."
    {
        return Err(BlobError::InvalidName);
    }
    Ok(name.to_owned())
}

#[cfg(test)]
mod test {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn authorization_is_scoped_to_endpoint_and_hash() {
        let authorization = ShareAuthorization::default();
        let first = iroh::SecretKey::generate().public();
        let second = iroh::SecretKey::generate().public();
        let hash = Hash::new(b"trusted content");
        let other_hash = Hash::new(b"other content");

        authorization.allow(first, hash);

        assert!(authorization.allows(first, hash));
        assert!(!authorization.allows(second, hash));
        assert!(!authorization.allows(first, other_hash));
    }

    #[test]
    fn authorization_cap_evicts_oldest_and_revoke_removes_hash() {
        let authorization = ShareAuthorization::default();
        let peer = iroh::SecretKey::generate().public();
        let mut hashes = Vec::new();
        for index in 0..(MAX_AUTHORIZATIONS + 2) {
            let hash = Hash::new(format!("content-{index}").as_bytes());
            authorization.allow(peer, hash);
            hashes.push(hash);
        }
        assert!(!authorization.allows(peer, hashes[0]));
        assert!(!authorization.allows(peer, hashes[1]));
        assert!(authorization.allows(peer, hashes[2]));
        assert!(authorization.allows(peer, *hashes.last().unwrap()));
        authorization.revoke_hash(hashes[2]);
        assert!(!authorization.allows(peer, hashes[2]));
        authorization.clear();
        assert!(!authorization.allows(peer, *hashes.last().unwrap()));
    }

    #[test]
    fn safe_file_name_rejects_traversal() {
        assert!(safe_file_name("report.txt").is_ok());
        assert!(safe_file_name("../report.txt").is_err());
        assert!(safe_file_name("..").is_err());
        assert!(safe_file_name("a/b").is_err());
    }

    #[test]
    fn service_without_attach_reports_not_attached() {
        let service: Arc<dyn BlobService> = Arc::new(BlobsService {
            loaded: RwLock::new(None),
        });
        let error = service.ticket(&"0".repeat(64)).unwrap_err();
        assert!(matches!(error, BlobError::NotAttached));
    }
}
