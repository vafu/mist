#![allow(clippy::missing_errors_doc)]
#![allow(clippy::unused_self)]
#![allow(clippy::too_many_lines)]
//! Encrypted vault extension for Mist.
//!
//! This extension owns the `iroh-replica` node, vault metadata, local directory
//! bindings, and grant delivery over the `vault` channel. It serves the
//! `iroh-docs` and `iroh-gossip` ALPNs through the runtime host.

use std::collections::HashMap;
use std::fmt::Debug;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use iroh_replica::crypto::VaultKey;
use iroh_replica::iroh_backend::IrohNode;
use iroh_replica::{Vault as ReplicaVault, VaultAccess as ReplicaAccess, VaultId, VaultTicket};
use mist_ext_blobs::{BlobService, ReplicaNode};
use mist_sdk::{
    ChannelError, ChannelHandler, DeviceInfo, Extension, Host, HostError, ProtocolHandler,
};
use prost::Message;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[allow(clippy::all, clippy::pedantic)]
mod wire {
    include!(concat!(env!("OUT_DIR"), "/mist.v1.rs"));
}

/// Access level granted to a device for one vault.
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum VaultAccess {
    Read,
    Write,
}

/// One vault known to the local runtime.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Vault {
    pub vault_id: String,
    pub name: String,
    pub access: VaultAccess,
}

/// One device's membership in a vault.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VaultMember {
    pub vault_id: String,
    pub endpoint_id: String,
    pub device: DeviceInfo,
    pub access: VaultAccess,
    pub granted: bool,
}

/// Failure while creating or granting vault access.
#[cfg_attr(feature = "ffi", derive(uniffi::Error))]
#[derive(Debug, Error)]
pub enum VaultError {
    #[error("vault name must contain between 1 and 128 characters")]
    InvalidName,
    #[error("unknown vault {vault_id}")]
    UnknownVault { vault_id: String },
    #[error("unknown paired device {endpoint_id}")]
    UnknownDevice { endpoint_id: String },
    #[error("invalid endpoint ID: {reason}")]
    InvalidEndpointId { reason: String },
    #[error("vault replication failed: {reason}")]
    Replication { reason: String },
    #[error("vault storage failed: {reason}")]
    Storage { reason: String },
    #[error("vault grant distribution failed: {reason}")]
    Distribution { reason: String },
    #[error("vault secret operation failed: {reason}")]
    Secret { reason: String },
    #[error("invalid vault path: {reason}")]
    InvalidPath { reason: String },
    #[error("vault path is already bound: {path}")]
    PathInUse { path: String },
    #[error("vault executor failed: {reason}")]
    Executor { reason: String },
}

/// Resolves vaults to local directories.
#[async_trait]
pub trait VaultResolver: Send + Sync + Debug {
    fn resolve(&self, vault_id: String) -> Result<String, VaultError>;
    fn bind(&self, vault_id: String, path: String) -> Result<(), VaultError>;
    fn unbind(&self, vault_id: String) -> Result<(), VaultError>;
}

/// Creates, lists, and grants access to encrypted vaults.
#[async_trait]
pub trait Vaults: Send + Sync + Debug {
    async fn create(&self, name: String, path: String) -> Result<Vault, VaultError>;
    fn list(&self) -> Result<Vec<Vault>, VaultError>;
    fn members(&self, vault_id: String) -> Result<Vec<VaultMember>, VaultError>;
    async fn grant(
        &self,
        vault_id: String,
        endpoint_id: String,
        access: VaultAccess,
    ) -> Result<VaultMember, VaultError>;
}

const CHANNEL: &str = "vault";
const KV_NAMESPACE: &str = "vault";

#[derive(Clone, Debug, Deserialize, Serialize)]
struct StoredVault {
    vault_id: String,
    name: String,
    access: VaultAccess,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct StoredMember {
    vault_id: String,
    endpoint_id: String,
    access: VaultAccess,
    granted: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct StoredLocation {
    vault_id: String,
    path: String,
}

/// Extension implementation attached to a Mist runtime.
#[derive(Debug)]
pub struct VaultExtension {
    shared: Arc<Shared>,
    vaults: Arc<VaultService>,
}

impl VaultExtension {
    #[must_use]
    pub fn new(blobs: Arc<dyn BlobService>, docs_directory: PathBuf) -> Arc<Self> {
        let shared = Arc::new(Shared::new(blobs, docs_directory));
        let vaults = Arc::new(VaultService {
            shared: Arc::clone(&shared),
        });
        Arc::new(Self { shared, vaults })
    }

    #[must_use]
    pub fn vaults(&self) -> Arc<dyn Vaults> {
        self.vaults.clone()
    }

    #[must_use]
    pub fn resolver(&self) -> Arc<dyn VaultResolver> {
        self.vaults.clone()
    }
}

#[async_trait]
impl Extension for VaultExtension {
    fn descriptor(&self) -> mist_sdk::ExtensionDescriptor {
        mist_sdk::ExtensionDescriptor {
            id: "vault".to_owned(),
            version: "1".to_owned(),
            channels: vec![CHANNEL.to_owned()],
            protocols: IrohNode::alpns().iter().map(|alpn| alpn.to_vec()).collect(),
        }
    }

    async fn attach(&self, host: Arc<dyn Host>) -> Result<(), HostError> {
        *self
            .shared
            .host
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(host.clone());
        let transport = host
            .iroh_transport()
            .ok_or_else(|| HostError::Other("Iroh transport is unavailable".to_owned()))?;
        let node = self
            .shared
            .blobs
            .open_replica_node(
                transport.endpoint(),
                Some(self.shared.docs_directory.clone()),
            )
            .await
            .map_err(|error| HostError::Other(error.to_string()))?;
        for alpn in node.alpns() {
            let handler: Arc<dyn ProtocolHandler> = Arc::new(VaultProtocol {
                node: Arc::clone(&node),
            });
            transport.attach_protocol(alpn.to_vec(), handler)?;
        }
        *self
            .shared
            .node
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(node);
        let handler: Arc<dyn ChannelHandler> = Arc::new(VaultHandler {
            shared: Arc::clone(&self.shared),
        });
        host.attach_channel(CHANNEL.to_owned(), handler)
    }

    async fn shutdown(&self) -> Result<(), HostError> {
        let node = self
            .shared
            .node
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(node) = node {
            node.shutdown().await.map_err(|error| {
                HostError::Other(format!("failed to stop replica node: {error}"))
            })?;
        }
        Ok(())
    }
}

#[derive(Debug)]
struct VaultProtocol {
    node: Arc<dyn ReplicaNode>,
}

#[async_trait]
impl ProtocolHandler for VaultProtocol {
    async fn handle_connection(&self, connection: iroh::endpoint::Connection) {
        self.node.accept(connection).await;
    }
}

#[derive(Debug)]
struct Shared {
    host: Mutex<Option<Arc<dyn Host>>>,
    blobs: Arc<dyn BlobService>,
    docs_directory: PathBuf,
    node: Mutex<Option<Arc<dyn ReplicaNode>>>,
    registry: Mutex<HashMap<String, ReplicaVault>>,
}

impl Shared {
    fn new(blobs: Arc<dyn BlobService>, docs_directory: PathBuf) -> Self {
        Self {
            host: Mutex::new(None),
            blobs,
            docs_directory,
            node: Mutex::new(None),
            registry: Mutex::new(HashMap::new()),
        }
    }

    fn node(&self) -> Result<Arc<dyn ReplicaNode>, VaultError> {
        self.node
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| VaultError::Storage {
                reason: "vault extension is not attached".to_owned(),
            })
    }

    fn registry_get(&self, vault_id: &str) -> Option<ReplicaVault> {
        self.registry
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(vault_id)
            .cloned()
    }

    fn registry_insert(&self, vault_id: String, vault: ReplicaVault) {
        self.registry
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(vault_id, vault);
    }

    fn registry_remove(&self, vault_id: &str) {
        self.registry
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(vault_id);
    }

    fn load_key(&self, host: &Arc<dyn Host>, vault_id: &str) -> Result<VaultKey, VaultError> {
        let bytes = host
            .secret_get(format!("vault-key:{vault_id}"))
            .map_err(|error| VaultError::Secret {
                reason: error.to_string(),
            })?
            .ok_or_else(|| VaultError::Secret {
                reason: format!("vault key for {vault_id} is missing"),
            })?;
        let bytes: [u8; 32] = bytes
            .try_into()
            .map_err(|bytes: Vec<u8>| VaultError::Secret {
                reason: format!(
                    "vault key for {vault_id} has {} bytes instead of 32",
                    bytes.len()
                ),
            })?;
        Ok(VaultKey::from_bytes(bytes))
    }

    fn host(&self) -> Result<Arc<dyn Host>, VaultError> {
        self.host
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| VaultError::Storage {
                reason: "extension is not attached".to_owned(),
            })
    }

    fn kv_get_json<T: for<'de> Deserialize<'de>>(
        &self,
        host: &Arc<dyn Host>,
        key: &str,
    ) -> Result<Option<T>, VaultError> {
        let Some(bytes) = host
            .kv_get(KV_NAMESPACE.to_owned(), key.to_owned())
            .map_err(|error| storage(&error))?
        else {
            return Ok(None);
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| VaultError::Storage {
                reason: error.to_string(),
            })
    }

    fn kv_set_json<T: Serialize>(
        &self,
        host: &Arc<dyn Host>,
        key: &str,
        value: &T,
    ) -> Result<(), VaultError> {
        let bytes = serde_json::to_vec(value).map_err(|error| VaultError::Storage {
            reason: error.to_string(),
        })?;
        host.kv_set(KV_NAMESPACE.to_owned(), key.to_owned(), bytes)
            .map_err(|error| storage(&error))
    }

    fn load_vault(
        &self,
        host: &Arc<dyn Host>,
        vault_id: &str,
    ) -> Result<Option<StoredVault>, VaultError> {
        self.kv_get_json(host, &format!("vault:{vault_id}"))
    }

    fn load_members(
        &self,
        host: &Arc<dyn Host>,
        vault_id: &str,
    ) -> Result<Vec<StoredMember>, VaultError> {
        let rows = host
            .kv_list(KV_NAMESPACE.to_owned(), format!("member:{vault_id}:"))
            .map_err(|error| storage(&error))?;
        rows.into_iter()
            .map(|(_, bytes)| {
                serde_json::from_slice(&bytes).map_err(|error| VaultError::Storage {
                    reason: error.to_string(),
                })
            })
            .collect()
    }

    fn bind_location(
        &self,
        host: &Arc<dyn Host>,
        vault_id: &str,
        path: &Path,
    ) -> Result<(), VaultError> {
        let canonical = canonical_directory(path)?;
        let owner = host
            .kv_get(
                KV_NAMESPACE.to_owned(),
                format!("location:{}", canonical.display()),
            )
            .map_err(|error| storage(&error))?;
        if let Some(bytes) = owner
            && let Ok(StoredLocation {
                vault_id: existing, ..
            }) = serde_json::from_slice::<StoredLocation>(&bytes)
            && existing != vault_id
        {
            return Err(VaultError::PathInUse {
                path: canonical.to_string_lossy().into_owned(),
            });
        }
        self.kv_set_json(
            host,
            &format!("location:{}", canonical.display()),
            &StoredLocation {
                vault_id: vault_id.to_owned(),
                path: canonical.to_string_lossy().into_owned(),
            },
        )
    }
}

fn storage(error: &mist_sdk::HostError) -> VaultError {
    VaultError::Storage {
        reason: error.to_string(),
    }
}

fn canonical_directory(path: &Path) -> Result<PathBuf, VaultError> {
    if !path.is_absolute() {
        return Err(VaultError::InvalidPath {
            reason: format!("{} is not an absolute path", path.display()),
        });
    }
    let canonical = std::fs::canonicalize(path).map_err(|error| VaultError::InvalidPath {
        reason: format!("{} cannot be resolved: {error}", path.display()),
    })?;
    let metadata = std::fs::metadata(&canonical).map_err(|error| VaultError::InvalidPath {
        reason: format!("{} cannot be read: {error}", canonical.display()),
    })?;
    if !metadata.is_dir() {
        return Err(VaultError::InvalidPath {
            reason: format!("{} is not a directory", canonical.display()),
        });
    }
    Ok(canonical)
}

fn access_code(access: VaultAccess) -> u32 {
    match access {
        VaultAccess::Read => 0,
        VaultAccess::Write => 1,
    }
}

fn decode_access(value: u32) -> Option<VaultAccess> {
    match value {
        0 => Some(VaultAccess::Read),
        1 => Some(VaultAccess::Write),
        _ => None,
    }
}

#[derive(Debug)]
struct VaultService {
    shared: Arc<Shared>,
}

#[async_trait]
impl Vaults for VaultService {
    #[allow(clippy::too_many_lines)]
    async fn create(&self, name: String, path: String) -> Result<Vault, VaultError> {
        let name = name.trim().to_owned();
        if name.is_empty() || name.chars().count() > 128 {
            return Err(VaultError::InvalidName);
        }
        let host = self.shared.host()?;
        let path = PathBuf::from(path);
        let canonical = canonical_directory(&path)?;
        let location_key = format!("location:{}", canonical.display());
        if host
            .kv_get(KV_NAMESPACE.to_owned(), location_key.clone())
            .map_err(|error| storage(&error))?
            .is_some()
        {
            return Err(VaultError::PathInUse {
                path: canonical.to_string_lossy().into_owned(),
            });
        }
        let node = self.shared.node()?;
        let replica = node
            .create_vault()
            .await
            .map_err(|error| VaultError::Replication {
                reason: error.to_string(),
            })?;
        let vault_id = replica.vault_id().as_str().to_owned();
        let key = VaultKey::generate();
        let result = async {
            host.secret_set(format!("vault-key:{vault_id}"), key.to_bytes().to_vec())
                .map_err(|error| VaultError::Secret {
                    reason: error.to_string(),
                })?;
            let vault = ReplicaVault::new(replica, key);
            self.shared.registry_insert(vault_id.clone(), vault);
            let stored = StoredVault {
                vault_id: vault_id.clone(),
                name: name.clone(),
                access: VaultAccess::Write,
            };
            self.shared
                .kv_set_json(&host, &format!("vault:{}", stored.vault_id), &stored)?;
            let members_key = format!("member:{}:{}", stored.vault_id, host.endpoint_id());
            self.shared.kv_set_json(
                &host,
                &members_key,
                &StoredMember {
                    vault_id: stored.vault_id.clone(),
                    endpoint_id: host.endpoint_id(),
                    access: VaultAccess::Write,
                    granted: true,
                },
            )?;
            self.shared
                .bind_location(&host, &stored.vault_id, &canonical)?;
            Ok::<(String, String), VaultError>((stored.vault_id, name.clone()))
        }
        .await;
        match result {
            Ok((vault_id, name)) => Ok(Vault {
                vault_id,
                name,
                access: VaultAccess::Write,
            }),
            Err(error) => {
                self.shared.registry_remove(&vault_id);
                let _ = host.kv_delete(KV_NAMESPACE.to_owned(), format!("vault:{vault_id}"));
                let _ = host.kv_delete(
                    KV_NAMESPACE.to_owned(),
                    format!("member:{vault_id}:{}", host.endpoint_id()),
                );
                let location_ours = host
                    .kv_get(KV_NAMESPACE.to_owned(), location_key.clone())
                    .ok()
                    .flatten()
                    .and_then(|bytes| serde_json::from_slice::<StoredLocation>(&bytes).ok())
                    .is_some_and(|location| location.vault_id == vault_id);
                if location_ours {
                    let _ = host.kv_delete(KV_NAMESPACE.to_owned(), location_key);
                }
                let _ = host.secret_delete(format!("vault-key:{vault_id}"));
                Err(error)
            }
        }
    }

    fn list(&self) -> Result<Vec<Vault>, VaultError> {
        let host = self.shared.host()?;
        let rows = host
            .kv_list(KV_NAMESPACE.to_owned(), "vault:".to_owned())
            .map_err(|error| storage(&error))?;
        rows.into_iter()
            .map(|(_, bytes)| {
                let stored: StoredVault =
                    serde_json::from_slice(&bytes).map_err(|error| VaultError::Storage {
                        reason: error.to_string(),
                    })?;
                Ok(Vault {
                    vault_id: stored.vault_id,
                    name: stored.name,
                    access: stored.access,
                })
            })
            .collect()
    }

    fn members(&self, vault_id: String) -> Result<Vec<VaultMember>, VaultError> {
        let host = self.shared.host()?;
        if self.shared.load_vault(&host, &vault_id)?.is_none() {
            return Err(VaultError::UnknownVault { vault_id });
        }
        let devices = host.device_manager().list();
        let local_endpoint_id = host.endpoint_id();
        let local_device = host.device_info();
        Ok(self
            .shared
            .load_members(&host, &vault_id)?
            .into_iter()
            .map(|member| {
                let device = if member.endpoint_id == local_endpoint_id {
                    local_device.clone()
                } else {
                    devices
                        .iter()
                        .find(|device| device.endpoint_id == member.endpoint_id)
                        .map_or_else(
                            || DeviceInfo {
                                display_name: member.endpoint_id.clone(),
                                device_class: mist_sdk::DeviceClass::Other,
                                platform: mist_sdk::Platform::Other,
                            },
                            |device| device.device.clone(),
                        )
                };
                VaultMember {
                    vault_id: member.vault_id,
                    endpoint_id: member.endpoint_id,
                    device,
                    access: member.access,
                    granted: member.granted,
                }
            })
            .collect())
    }

    async fn grant(
        &self,
        vault_id: String,
        endpoint_id: String,
        access: VaultAccess,
    ) -> Result<VaultMember, VaultError> {
        let host = self.shared.host()?;
        let stored =
            self.shared
                .load_vault(&host, &vault_id)?
                .ok_or_else(|| VaultError::UnknownVault {
                    vault_id: vault_id.clone(),
                })?;
        if endpoint_id == host.endpoint_id() {
            return Err(VaultError::UnknownDevice { endpoint_id });
        }
        let device = host
            .device_manager()
            .get(endpoint_id.clone())
            .map_err(|_| VaultError::UnknownDevice {
                endpoint_id: endpoint_id.clone(),
            })?
            .device;
        let key = self.shared.load_key(&host, &vault_id)?;
        let vault = if let Some(vault) = self.shared.registry_get(&vault_id) {
            vault
        } else {
            let node = self.shared.node()?;
            let replica = node
                .open_vault(VaultId::new(vault_id.clone()))
                .await
                .map_err(|error| VaultError::Replication {
                    reason: error.to_string(),
                })?;
            let vault = ReplicaVault::new(replica, key.clone());
            self.shared.registry_insert(vault_id.clone(), vault.clone());
            vault
        };
        let replica_access = if matches!(access, VaultAccess::Write) {
            ReplicaAccess::Write
        } else {
            ReplicaAccess::Read
        };
        let ticket =
            vault
                .ticket(replica_access)
                .await
                .map_err(|error| VaultError::Replication {
                    reason: error.to_string(),
                })?;
        let member_key = format!("member:{vault_id}:{endpoint_id}");
        let previous: Option<StoredMember> = self.shared.kv_get_json(&host, &member_key)?;
        let member = StoredMember {
            vault_id: vault_id.clone(),
            endpoint_id: endpoint_id.clone(),
            access,
            granted: false,
        };
        self.shared.kv_set_json(&host, &member_key, &member)?;
        let restore_member = || match &previous {
            Some(previous) => {
                let _ = self.shared.kv_set_json(&host, &member_key, previous);
            }
            None => {
                let _ = host.kv_delete(KV_NAMESPACE.to_owned(), member_key.clone());
            }
        };
        let request = wire::VaultFrame {
            body: Some(wire::vault_frame::Body::Grant(wire::VaultGrant {
                vault_id: vault_id.clone(),
                name: stored.name,
                ticket: ticket.as_str().to_owned(),
                key: key.to_bytes().to_vec(),
                access: access_code(access),
            })),
        }
        .encode_to_vec();
        let response = match host
            .request(endpoint_id.clone(), CHANNEL.to_owned(), request)
            .await
        {
            Ok(response) => response,
            Err(error) => {
                restore_member();
                return Err(VaultError::Distribution {
                    reason: error.to_string(),
                });
            }
        };
        let ack = match wire::VaultFrame::decode(response.as_slice()) {
            Ok(ack) => ack,
            Err(error) => {
                restore_member();
                return Err(VaultError::Distribution {
                    reason: error.to_string(),
                });
            }
        };
        let accepted = matches!(
            ack.body,
            Some(wire::vault_frame::Body::Ack(wire::VaultGrantAck {
                accepted: true,
                ..
            }))
        );
        if !accepted {
            restore_member();
            return Err(VaultError::Distribution {
                reason: "vault grant was rejected".to_owned(),
            });
        }
        let member = StoredMember {
            granted: true,
            ..member
        };
        self.shared.kv_set_json(&host, &member_key, &member)?;
        Ok(VaultMember {
            vault_id,
            endpoint_id,
            device,
            access,
            granted: true,
        })
    }
}

impl VaultResolver for VaultService {
    fn resolve(&self, vault_id: String) -> Result<String, VaultError> {
        let host = self.shared.host()?;
        let mut found = None;
        for (_, bytes) in host
            .kv_list(KV_NAMESPACE.to_owned(), "location:".to_owned())
            .map_err(|error| storage(&error))?
        {
            let location: StoredLocation =
                serde_json::from_slice(&bytes).map_err(|error| VaultError::Storage {
                    reason: error.to_string(),
                })?;
            if location.vault_id == vault_id {
                found = Some(location.path);
            }
        }
        found.ok_or(VaultError::UnknownVault { vault_id })
    }

    fn bind(&self, vault_id: String, path: String) -> Result<(), VaultError> {
        let host = self.shared.host()?;
        if self.shared.load_vault(&host, &vault_id)?.is_none() {
            return Err(VaultError::UnknownVault { vault_id });
        }
        self.shared
            .bind_location(&host, &vault_id, &PathBuf::from(path))
    }

    fn unbind(&self, vault_id: String) -> Result<(), VaultError> {
        let host = self.shared.host()?;
        for (key, bytes) in host
            .kv_list(KV_NAMESPACE.to_owned(), "location:".to_owned())
            .map_err(|error| storage(&error))?
        {
            let location: StoredLocation =
                serde_json::from_slice(&bytes).map_err(|error| VaultError::Storage {
                    reason: error.to_string(),
                })?;
            if location.vault_id == vault_id {
                host.kv_delete(KV_NAMESPACE.to_owned(), key)
                    .map_err(|error| storage(&error))?;
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
struct VaultHandler {
    shared: Arc<Shared>,
}

#[async_trait]
impl ChannelHandler for VaultHandler {
    async fn handle_frame(&self, _source: String, _payload: Vec<u8>) -> Result<(), ChannelError> {
        Err("vault channel requires request/response".to_owned().into())
    }

    async fn handle_request(
        &self,
        _source: String,
        payload: Vec<u8>,
    ) -> Result<Vec<u8>, ChannelError> {
        let frame =
            wire::VaultFrame::decode(payload.as_slice()).map_err(|error| error.to_string())?;
        let Some(wire::vault_frame::Body::Grant(grant)) = frame.body else {
            return Err("unexpected vault frame".to_owned().into());
        };
        let host = self.shared.host().map_err(|error| error.to_string())?;
        let access =
            decode_access(grant.access).ok_or_else(|| "unknown vault access".to_owned())?;
        if grant.vault_id.is_empty() || grant.ticket.is_empty() {
            return Err("vault grant is incomplete".to_owned().into());
        }
        let key_bytes: [u8; 32] = grant.key.try_into().map_err(|bytes: Vec<u8>| {
            format!("vault key has {} bytes instead of 32", bytes.len())
        })?;
        let node = self.shared.node().map_err(|error| error.to_string())?;
        let replica = node
            .join_vault(VaultTicket::new(grant.ticket.clone()))
            .await
            .map_err(|error| format!("failed to join vault: {error}"))?;
        if replica.vault_id().as_str() != grant.vault_id {
            return Err("vault id does not match ticket".to_owned().into());
        }
        let key = VaultKey::from_bytes(key_bytes);
        host.secret_set(format!("vault-key:{}", grant.vault_id), key_bytes.to_vec())
            .map_err(|error| error.to_string())?;
        let name = if grant.name.trim().is_empty() {
            "Shared vault".to_owned()
        } else {
            grant.name.clone()
        };
        self.shared
            .kv_set_json(
                &host,
                &format!("vault:{}", grant.vault_id),
                &StoredVault {
                    vault_id: grant.vault_id.clone(),
                    name,
                    access,
                },
            )
            .map_err(|error| error.to_string())?;
        for endpoint_id in [host.endpoint_id(), _source] {
            self.shared
                .kv_set_json(
                    &host,
                    &format!("member:{}:{endpoint_id}", grant.vault_id),
                    &StoredMember {
                        vault_id: grant.vault_id.clone(),
                        endpoint_id,
                        access,
                        granted: true,
                    },
                )
                .map_err(|error| error.to_string())?;
        }
        let vault = ReplicaVault::new(replica, key);
        self.shared.registry_insert(grant.vault_id.clone(), vault);
        Ok(wire::VaultFrame {
            body: Some(wire::vault_frame::Body::Ack(wire::VaultGrantAck {
                vault_id: grant.vault_id,
                accepted: true,
                reason: String::new(),
            })),
        }
        .encode_to_vec())
    }
}

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();
