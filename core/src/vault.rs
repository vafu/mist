//! Encrypted vault service over `iroh-replica`.

use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::PoisonError;

use async_trait::async_trait;
use iroh::EndpointId;
use iroh_replica::crypto::VaultKey;
use iroh_replica::{
    Replica, Vault as ReplicaVault, VaultAccess as ReplicaAccess, VaultId, VaultTicket,
};
use mist_app_contract::{
    DeviceClass, DeviceInfo, Platform, Vault, VaultAccess, VaultError, VaultMember, Vaults,
};

use crate::VAULT_ALPN;
use crate::protocol::read_message;
use crate::protocol::wire::{VaultGrant, VaultGrantAck};
use crate::protocol::write_message;
use crate::runtime::Session;
use crate::secrets::{SecretError, SecretStore, vault_key_name};
use crate::storage::{StoreError, StoredVault, StoredVaultMember};
use crate::vault_resolver::canonical_directory;

#[derive(Clone, Debug)]
pub(crate) struct IrohVaults {
    session: Arc<Session>,
}

impl IrohVaults {
    pub(crate) fn new(session: Arc<Session>) -> Self {
        Self { session }
    }
}

#[async_trait]
impl Vaults for IrohVaults {
    async fn create(&self, name: String, path: PathBuf) -> Result<Vault, VaultError> {
        let session = Arc::clone(&self.session);
        let executor = session.executor().clone();
        executor
            .spawn(async move { create_vault(&session, name, path).await })
            .await
            .map_err(|error| VaultError::Replication {
                reason: error.to_string(),
            })?
    }

    fn list(&self) -> Result<Vec<Vault>, VaultError> {
        let vaults = self
            .session
            .state_store()
            .load_vaults()
            .map_err(|error| storage_error(&error))?;
        Ok(vaults
            .into_iter()
            .map(|vault| Vault {
                vault_id: vault.vault_id,
                name: vault.name,
                access: vault.access,
            })
            .collect())
    }

    fn members(&self, vault_id: String) -> Result<Vec<VaultMember>, VaultError> {
        let store = self.session.state_store();
        if store
            .load_vault(&vault_id)
            .map_err(|error| storage_error(&error))?
            .is_none()
        {
            return Err(VaultError::UnknownVault { vault_id });
        }
        let members = store
            .load_vault_members(&vault_id)
            .map_err(|error| storage_error(&error))?;
        Ok(members
            .into_iter()
            .map(|member| {
                let device = self.device_info(member.endpoint_id);
                VaultMember {
                    vault_id: member.vault_id,
                    endpoint_id: member.endpoint_id.to_string(),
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
        let endpoint =
            EndpointId::from_str(&endpoint_id).map_err(|error| VaultError::InvalidEndpointId {
                reason: error.to_string(),
            })?;
        let session = Arc::clone(&self.session);
        let executor = session.executor().clone();
        executor
            .spawn(async move { grant_vault(&session, vault_id, endpoint, access).await })
            .await
            .map_err(|error| VaultError::Distribution {
                reason: error.to_string(),
            })?
    }
}

impl IrohVaults {
    fn device_info(&self, endpoint_id: EndpointId) -> DeviceInfo {
        if endpoint_id == self.session.endpoint().id() {
            return self.session.device_info().clone();
        }
        self.session
            .device_info_of(endpoint_id)
            .unwrap_or_else(|| DeviceInfo {
                display_name: endpoint_id.to_string(),
                device_class: DeviceClass::Other,
                platform: Platform::Other,
            })
    }
}

async fn create_vault(
    session: &Arc<Session>,
    name: String,
    path: PathBuf,
) -> Result<Vault, VaultError> {
    if name.trim().is_empty() || name.chars().count() > 128 {
        return Err(VaultError::InvalidName);
    }
    let path = canonical_directory(&path)?;
    if let Some(_owner) = session
        .state_store()
        .vault_id_for_location(&path)
        .map_err(|error| storage_error(&error))?
    {
        return Err(VaultError::PathInUse {
            path: path.to_string_lossy().into_owned(),
        });
    }
    let replica = session
        .node()
        .create_vault()
        .await
        .map_err(|error| VaultError::Replication {
            reason: error.to_string(),
        })?;
    let vault_id = replica.vault_id().as_str().to_owned();
    let key = VaultKey::generate();
    session
        .secrets()
        .set(&vault_key_name(&vault_id), &key.to_bytes())
        .map_err(|error| secret_error(&error))?;
    session
        .state_store()
        .upsert_vault(&StoredVault {
            vault_id: vault_id.clone(),
            name: name.clone(),
            access: VaultAccess::Write,
        })
        .map_err(|error| storage_error(&error))?;
    session
        .state_store()
        .upsert_vault_member(&StoredVaultMember {
            vault_id: vault_id.clone(),
            endpoint_id: session.endpoint().id(),
            access: VaultAccess::Write,
            granted: true,
        })
        .map_err(|error| storage_error(&error))?;
    session
        .state_store()
        .set_vault_location(&vault_id, &path)
        .map_err(|error| storage_error(&error))?;
    let vault = ReplicaVault::new(Arc::new(replica), key);
    session
        .vault_registry()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(vault_id.clone(), vault);
    Ok(Vault {
        vault_id,
        name,
        access: VaultAccess::Write,
    })
}

async fn grant_vault(
    session: &Arc<Session>,
    vault_id: String,
    endpoint_id: EndpointId,
    access: VaultAccess,
) -> Result<VaultMember, VaultError> {
    let stored = session
        .state_store()
        .load_vault(&vault_id)
        .map_err(|error| storage_error(&error))?
        .ok_or_else(|| VaultError::UnknownVault {
            vault_id: vault_id.clone(),
        })?;
    if endpoint_id == session.endpoint().id() {
        return Err(VaultError::UnknownDevice {
            endpoint_id: endpoint_id.to_string(),
        });
    }
    let device = session
        .device_info_of(endpoint_id)
        .ok_or_else(|| VaultError::UnknownDevice {
            endpoint_id: endpoint_id.to_string(),
        })?;
    let key = load_vault_key(session.secrets(), &vault_id)?;
    let vault = vault_handle(session, &vault_id, key.clone()).await?;
    let ticket = vault
        .ticket(to_replica_access(access))
        .await
        .map_err(|error| VaultError::Replication {
            reason: error.to_string(),
        })?;
    session
        .state_store()
        .upsert_vault_member(&StoredVaultMember {
            vault_id: vault_id.clone(),
            endpoint_id,
            access,
            granted: false,
        })
        .map_err(|error| storage_error(&error))?;
    let connection = session
        .endpoint()
        .connect(endpoint_id, VAULT_ALPN)
        .await
        .map_err(|error| VaultError::Distribution {
            reason: error.to_string(),
        })?;
    let (mut send, mut recv) =
        connection
            .open_bi()
            .await
            .map_err(|error| VaultError::Distribution {
                reason: error.to_string(),
            })?;
    let grant = VaultGrant {
        vault_id: vault_id.clone(),
        name: stored.name,
        ticket: ticket.as_str().to_owned(),
        key: key.to_bytes().to_vec(),
        access: access_code(access),
    };
    write_message(&mut send, &grant)
        .await
        .map_err(|error| VaultError::Distribution {
            reason: error.to_string(),
        })?;
    let _ = send.finish();
    let ack: VaultGrantAck =
        read_message(&mut recv)
            .await
            .map_err(|error| VaultError::Distribution {
                reason: error.to_string(),
            })?;
    if !ack.accepted {
        return Err(VaultError::Distribution {
            reason: if ack.reason.is_empty() {
                "vault grant was rejected".to_owned()
            } else {
                ack.reason
            },
        });
    }
    session
        .state_store()
        .upsert_vault_member(&StoredVaultMember {
            vault_id: vault_id.clone(),
            endpoint_id,
            access,
            granted: true,
        })
        .map_err(|error| storage_error(&error))?;
    Ok(VaultMember {
        vault_id,
        endpoint_id: endpoint_id.to_string(),
        device,
        access,
        granted: true,
    })
}

async fn vault_handle(
    session: &Arc<Session>,
    vault_id: &str,
    key: VaultKey,
) -> Result<ReplicaVault, VaultError> {
    if let Some(vault) = session
        .vault_registry()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(vault_id)
        .cloned()
    {
        return Ok(vault);
    }
    let replica = session
        .node()
        .open_vault(&VaultId::new(vault_id.to_owned()))
        .await
        .map_err(|error| VaultError::Replication {
            reason: error.to_string(),
        })?;
    let vault = ReplicaVault::new(Arc::new(replica), key);
    session
        .vault_registry()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(vault_id.to_owned(), vault.clone());
    Ok(vault)
}

fn load_vault_key(secrets: &Arc<dyn SecretStore>, vault_id: &str) -> Result<VaultKey, VaultError> {
    let key_name = vault_key_name(vault_id);
    let bytes = secrets
        .get(&key_name)
        .map_err(|error| secret_error(&error))?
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

pub(crate) async fn accept_vault_grant(
    session: Arc<Session>,
    connection: iroh::endpoint::Connection,
) {
    let remote_id = connection.remote_id();
    if !session.devices_contains(remote_id) {
        connection.close(2_u32.into(), b"unpaired endpoint");
        return;
    }
    let Ok((mut send, mut recv)) = connection.accept_bi().await else {
        return;
    };
    let Ok(grant) = read_message::<VaultGrant>(&mut recv).await else {
        connection.close(2_u32.into(), b"invalid vault grant");
        return;
    };
    let vault_id = grant.vault_id.clone();
    let ack = match receive_vault_grant(&session, remote_id, grant).await {
        Ok(()) => VaultGrantAck {
            vault_id,
            accepted: true,
            reason: String::new(),
        },
        Err(reason) => VaultGrantAck {
            vault_id,
            accepted: false,
            reason,
        },
    };
    let _ = write_message(&mut send, &ack).await;
    let _ = send.finish();
    let _ = send.stopped().await;
}

async fn receive_vault_grant(
    session: &Arc<Session>,
    remote_id: EndpointId,
    grant: VaultGrant,
) -> Result<(), String> {
    let access = decode_access(grant.access).ok_or_else(|| "unknown vault access".to_owned())?;
    let key_bytes: [u8; 32] = grant
        .key
        .try_into()
        .map_err(|bytes: Vec<u8>| format!("vault key has {} bytes instead of 32", bytes.len()))?;
    if grant.vault_id.is_empty() || grant.ticket.is_empty() {
        return Err("vault grant is incomplete".to_owned());
    }
    let replica = session
        .node()
        .join_vault(&VaultTicket::new(grant.ticket))
        .await
        .map_err(|error| format!("failed to join vault: {error}"))?;
    if replica.vault_id().as_str() != grant.vault_id {
        return Err("vault id does not match ticket".to_owned());
    }
    let key = VaultKey::from_bytes(key_bytes);
    session
        .secrets()
        .set(&vault_key_name(&grant.vault_id), &key_bytes)
        .map_err(|error| secret_error_text(&error))?;
    let name = match session
        .state_store()
        .load_vault(&grant.vault_id)
        .map_err(|error| storage_error_text(&error))?
    {
        Some(existing) => existing.name,
        None => {
            if grant.name.trim().is_empty() {
                "Shared vault".to_owned()
            } else {
                grant.name.clone()
            }
        }
    };
    session
        .state_store()
        .upsert_vault(&StoredVault {
            vault_id: grant.vault_id.clone(),
            name,
            access,
        })
        .map_err(|error| storage_error_text(&error))?;
    for endpoint_id in [session.endpoint().id(), remote_id] {
        session
            .state_store()
            .upsert_vault_member(&StoredVaultMember {
                vault_id: grant.vault_id.clone(),
                endpoint_id,
                access,
                granted: true,
            })
            .map_err(|error| storage_error_text(&error))?;
    }
    let vault = ReplicaVault::new(Arc::new(replica), key);
    session
        .vault_registry()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(grant.vault_id, vault);
    Ok(())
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

fn to_replica_access(access: VaultAccess) -> ReplicaAccess {
    match access {
        VaultAccess::Read => ReplicaAccess::Read,
        VaultAccess::Write => ReplicaAccess::Write,
    }
}

fn storage_error(error: &StoreError) -> VaultError {
    VaultError::Storage {
        reason: error.to_string(),
    }
}

fn storage_error_text(error: &StoreError) -> String {
    error.to_string()
}

fn secret_error(error: &SecretError) -> VaultError {
    VaultError::Secret {
        reason: error.to_string(),
    }
}

fn secret_error_text(error: &SecretError) -> String {
    error.to_string()
}
