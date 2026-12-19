use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Mutex, PoisonError};

use iroh::{EndpointId, RelayUrl, TransportAddr};
use iroh_base::CustomAddr;
use mist_app_contract::{
    Capability, CapabilityDirection, CapabilityState, DeviceClass, DeviceInfo, Platform,
    VaultAccess,
};
use rusqlite::{Connection, OptionalExtension, params};

use super::{
    AddressSource, StateStore, StoreError, StoredCapabilityPreference, StoredDevice,
    StoredPeerCapabilityPreferences, StoredPeerCapabilitySnapshot, StoredVault, StoredVaultMember,
};

#[derive(Debug)]
pub(crate) struct SqliteStateStore {
    connection: Mutex<Connection>,
}

impl SqliteStateStore {
    pub(crate) fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(StoreError::CreateDirectory)?;
        }
        Self::from_connection(Connection::open(path)?)
    }

    pub(crate) fn in_memory() -> Result<Self, StoreError> {
        Self::from_connection(Connection::open_in_memory()?)
    }

    fn from_connection(connection: Connection) -> Result<Self, StoreError> {
        connection.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS local_identity (
                 singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
                 secret_key BLOB NOT NULL CHECK (length(secret_key) = 32)
             );
             CREATE TABLE IF NOT EXISTS devices (
                 endpoint_id TEXT PRIMARY KEY NOT NULL,
                 display_name TEXT NOT NULL,
                 device_class INTEGER NOT NULL,
                 platform INTEGER NOT NULL,
                 selected INTEGER NOT NULL CHECK (selected IN (0, 1))
             );
             CREATE TABLE IF NOT EXISTS addresses (
                 endpoint_id TEXT NOT NULL REFERENCES devices(endpoint_id) ON DELETE CASCADE,
                 source TEXT NOT NULL,
                 kind INTEGER NOT NULL,
                 value TEXT NOT NULL,
                 PRIMARY KEY(endpoint_id, source, kind, value)
             );
             CREATE TABLE IF NOT EXISTS local_capabilities (
                 capability TEXT PRIMARY KEY NOT NULL,
                 enabled INTEGER NOT NULL CHECK (enabled IN (0, 1))
             );
             CREATE TABLE IF NOT EXISTS peer_capabilities (
                 endpoint_id TEXT NOT NULL REFERENCES devices(endpoint_id) ON DELETE CASCADE,
                 capability TEXT NOT NULL,
                 outbound INTEGER NOT NULL CHECK (outbound IN (0, 1)),
                 inbound INTEGER NOT NULL CHECK (inbound IN (0, 1)),
                 peer_outbound INTEGER NOT NULL CHECK (peer_outbound IN (0, 1)),
                 peer_inbound INTEGER NOT NULL CHECK (peer_inbound IN (0, 1)),
                 snapshot_seen INTEGER NOT NULL CHECK (snapshot_seen IN (0, 1)) DEFAULT 0,
                 PRIMARY KEY(endpoint_id, capability)
             );
             CREATE TABLE IF NOT EXISTS secrets (
                 key TEXT PRIMARY KEY NOT NULL,
                 value BLOB NOT NULL
             );
             CREATE TABLE IF NOT EXISTS vaults (
                 vault_id TEXT PRIMARY KEY NOT NULL,
                 name TEXT NOT NULL,
                 access INTEGER NOT NULL CHECK (access IN (0, 1))
             );
             CREATE TABLE IF NOT EXISTS vault_members (
                 vault_id TEXT NOT NULL REFERENCES vaults(vault_id) ON DELETE CASCADE,
                 endpoint_id TEXT NOT NULL,
                 access INTEGER NOT NULL CHECK (access IN (0, 1)),
                 granted INTEGER NOT NULL CHECK (granted IN (0, 1)),
                 PRIMARY KEY(vault_id, endpoint_id)
             );
             CREATE TABLE IF NOT EXISTS vault_locations (
                 vault_id TEXT PRIMARY KEY NOT NULL REFERENCES vaults(vault_id) ON DELETE CASCADE,
                 path TEXT NOT NULL UNIQUE
             );",
        )?;
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    fn connection(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

impl StateStore for SqliteStateStore {
    fn load_identity(&self) -> Result<Option<[u8; 32]>, StoreError> {
        let bytes = self
            .connection()
            .query_row(
                "SELECT secret_key FROM local_identity WHERE singleton = 1",
                [],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .optional()?;
        bytes
            .map(|bytes| {
                bytes.try_into().map_err(|bytes: Vec<u8>| {
                    StoreError::CorruptIdentity(format!(
                        "expected 32 secret-key bytes, found {}",
                        bytes.len()
                    ))
                })
            })
            .transpose()
    }

    fn save_identity(&self, identity: &[u8; 32]) -> Result<(), StoreError> {
        self.connection().execute(
            "INSERT INTO local_identity(singleton, secret_key) VALUES (1, ?1)
             ON CONFLICT(singleton) DO NOTHING",
            [identity.as_slice()],
        )?;
        let stored = self
            .load_identity()?
            .ok_or_else(|| StoreError::CorruptIdentity("identity disappeared after save".into()))?;
        if stored != *identity {
            return Err(StoreError::CorruptIdentity(
                "another identity already exists".into(),
            ));
        }
        Ok(())
    }

    fn delete_identity(&self) -> Result<(), StoreError> {
        self.connection()
            .execute("DELETE FROM local_identity WHERE singleton = 1", [])?;
        Ok(())
    }

    fn load_secret(&self, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self
            .connection()
            .query_row("SELECT value FROM secrets WHERE key = ?1", [key], |row| {
                row.get::<_, Vec<u8>>(0)
            })
            .optional()?)
    }

    fn save_secret(&self, key: &str, value: &[u8]) -> Result<(), StoreError> {
        self.connection().execute(
            "INSERT INTO secrets(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    fn delete_secret(&self, key: &str) -> Result<(), StoreError> {
        self.connection()
            .execute("DELETE FROM secrets WHERE key = ?1", [key])?;
        Ok(())
    }

    fn load_vaults(&self) -> Result<Vec<StoredVault>, StoreError> {
        let connection = self.connection();
        let mut statement =
            connection.prepare("SELECT vault_id, name, access FROM vaults ORDER BY vault_id")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        rows.map(|row| {
            let (vault_id, name, access) = row?;
            let access = decode_vault_access(access).ok_or_else(|| StoreError::CorruptVault {
                vault_id: vault_id.clone(),
                reason: format!("unknown vault access {access}"),
            })?;
            Ok(StoredVault {
                vault_id,
                name,
                access,
            })
        })
        .collect()
    }

    fn load_vault(&self, vault_id: &str) -> Result<Option<StoredVault>, StoreError> {
        let row = self
            .connection()
            .query_row(
                "SELECT vault_id, name, access FROM vaults WHERE vault_id = ?1",
                [vault_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?;
        row.map(|(vault_id, name, access)| {
            let access = decode_vault_access(access).ok_or_else(|| StoreError::CorruptVault {
                vault_id: vault_id.clone(),
                reason: format!("unknown vault access {access}"),
            })?;
            Ok(StoredVault {
                vault_id,
                name,
                access,
            })
        })
        .transpose()
    }

    fn upsert_vault(&self, vault: &StoredVault) -> Result<(), StoreError> {
        self.connection().execute(
            "INSERT INTO vaults(vault_id, name, access) VALUES (?1, ?2, ?3)
             ON CONFLICT(vault_id) DO UPDATE SET
                 name = excluded.name,
                 access = excluded.access",
            params![
                vault.vault_id,
                vault.name,
                encode_vault_access(vault.access),
            ],
        )?;
        Ok(())
    }

    fn load_vault_members(&self, vault_id: &str) -> Result<Vec<StoredVaultMember>, StoreError> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT endpoint_id, access, granted FROM vault_members
             WHERE vault_id = ?1 ORDER BY endpoint_id",
        )?;
        let rows = statement.query_map([vault_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, bool>(2)?,
            ))
        })?;
        rows.map(|row| {
            let (endpoint_id, access, granted) = row?;
            let endpoint_id =
                EndpointId::from_str(&endpoint_id).map_err(|error| StoreError::CorruptVault {
                    vault_id: vault_id.to_owned(),
                    reason: format!("invalid member endpoint {endpoint_id}: {error}"),
                })?;
            let access = decode_vault_access(access).ok_or_else(|| StoreError::CorruptVault {
                vault_id: vault_id.to_owned(),
                reason: format!("unknown member access {access}"),
            })?;
            Ok(StoredVaultMember {
                vault_id: vault_id.to_owned(),
                endpoint_id,
                access,
                granted,
            })
        })
        .collect()
    }

    fn upsert_vault_member(&self, member: &StoredVaultMember) -> Result<(), StoreError> {
        self.connection().execute(
            "INSERT INTO vault_members(vault_id, endpoint_id, access, granted)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(vault_id, endpoint_id) DO UPDATE SET
                 access = excluded.access,
                 granted = excluded.granted",
            params![
                member.vault_id,
                member.endpoint_id.to_string(),
                encode_vault_access(member.access),
                member.granted,
            ],
        )?;
        Ok(())
    }

    fn load_vault_location(&self, vault_id: &str) -> Result<Option<PathBuf>, StoreError> {
        let path = self
            .connection()
            .query_row(
                "SELECT path FROM vault_locations WHERE vault_id = ?1",
                [vault_id],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        Ok(path.map(PathBuf::from))
    }

    fn vault_id_for_location(&self, path: &Path) -> Result<Option<String>, StoreError> {
        Ok(self
            .connection()
            .query_row(
                "SELECT vault_id FROM vault_locations WHERE path = ?1",
                [path.to_string_lossy()],
                |row| row.get::<_, String>(0),
            )
            .optional()?)
    }

    fn set_vault_location(&self, vault_id: &str, path: &Path) -> Result<(), StoreError> {
        self.connection().execute(
            "INSERT INTO vault_locations(vault_id, path) VALUES (?1, ?2)
             ON CONFLICT(vault_id) DO UPDATE SET path = excluded.path",
            params![vault_id, path.to_string_lossy()],
        )?;
        Ok(())
    }

    fn remove_vault_location(&self, vault_id: &str) -> Result<(), StoreError> {
        self.connection().execute(
            "DELETE FROM vault_locations WHERE vault_id = ?1",
            [vault_id],
        )?;
        Ok(())
    }

    fn load_devices(&self) -> Result<Vec<StoredDevice>, StoreError> {
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT endpoint_id, display_name, device_class, platform, selected FROM devices",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, bool>(4)?,
            ))
        })?;
        rows.map(|row| {
            let (endpoint, display_name, class, platform, selected) = row?;
            let endpoint_id =
                EndpointId::from_str(&endpoint).map_err(|error| StoreError::CorruptDevice {
                    endpoint_id: endpoint.clone(),
                    reason: error.to_string(),
                })?;
            Ok(StoredDevice {
                endpoint_id,
                device: DeviceInfo {
                    display_name,
                    device_class: decode_class(class).ok_or_else(|| StoreError::CorruptDevice {
                        endpoint_id: endpoint.clone(),
                        reason: format!("unknown device class {class}"),
                    })?,
                    platform: decode_platform(platform).ok_or_else(|| {
                        StoreError::CorruptDevice {
                            endpoint_id: endpoint,
                            reason: format!("unknown platform {platform}"),
                        }
                    })?,
                },
                selected,
            })
        })
        .collect()
    }

    fn upsert_device(
        &self,
        endpoint_id: EndpointId,
        device: &DeviceInfo,
        selected_if_new: bool,
    ) -> Result<(), StoreError> {
        self.connection().execute(
            "INSERT INTO devices(endpoint_id, display_name, device_class, platform, selected)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(endpoint_id) DO UPDATE SET
                 display_name = excluded.display_name,
                 device_class = excluded.device_class,
                 platform = excluded.platform",
            params![
                endpoint_id.to_string(),
                device.display_name,
                encode_class(device.device_class),
                encode_platform(device.platform),
                selected_if_new,
            ],
        )?;
        Ok(())
    }

    fn set_selected(&self, endpoint_id: EndpointId, selected: bool) -> Result<(), StoreError> {
        self.connection().execute(
            "UPDATE devices SET selected = ?2 WHERE endpoint_id = ?1",
            params![endpoint_id.to_string(), selected],
        )?;
        Ok(())
    }

    fn forget_device(&self, endpoint_id: EndpointId) -> Result<(), StoreError> {
        self.connection().execute(
            "DELETE FROM devices WHERE endpoint_id = ?1",
            [endpoint_id.to_string()],
        )?;
        Ok(())
    }

    fn load_local_capabilities(&self) -> Result<Vec<(Capability, bool)>, StoreError> {
        let connection = self.connection();
        let mut statement = connection
            .prepare("SELECT capability, enabled FROM local_capabilities ORDER BY capability")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
        })?;
        rows.map(|row| {
            let (id, enabled) = row?;
            decode_capability(&id)
                .map(|capability| (capability, enabled))
                .ok_or_else(|| StoreError::CorruptCapability {
                    reason: format!("unknown local capability {id}"),
                })
        })
        .collect()
    }

    fn set_local_capability(
        &self,
        capability: Capability,
        enabled: bool,
    ) -> Result<(), StoreError> {
        self.connection().execute(
            "INSERT INTO local_capabilities(capability, enabled) VALUES (?1, ?2)
             ON CONFLICT(capability) DO UPDATE SET enabled = excluded.enabled",
            params![capability.id(), enabled],
        )?;
        Ok(())
    }

    fn load_peer_capabilities(
        &self,
        endpoint_id: EndpointId,
    ) -> Result<Option<StoredPeerCapabilityPreferences>, StoreError> {
        let endpoint = endpoint_id.to_string();
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT capability, outbound, inbound, peer_outbound, peer_inbound, snapshot_seen
             FROM peer_capabilities WHERE endpoint_id = ?1 ORDER BY capability",
        )?;
        let rows = statement.query_map([&endpoint], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, bool>(1)?,
                row.get::<_, bool>(2)?,
                row.get::<_, bool>(3)?,
                row.get::<_, bool>(4)?,
                row.get::<_, bool>(5)?,
            ))
        })?;
        let mut preferences = Vec::new();
        let mut snapshot_outbound = Vec::new();
        let mut snapshot_inbound = Vec::new();
        let mut snapshot_seen = false;
        for row in rows {
            let (id, outbound, inbound, peer_outbound, peer_inbound, seen) = row?;
            let capability =
                decode_capability(&id).ok_or_else(|| StoreError::CorruptCapability {
                    reason: format!("unknown peer capability {id}"),
                })?;
            preferences.push(StoredCapabilityPreference {
                capability,
                direction: CapabilityDirection::Outbound,
                state: state_from_bool(outbound),
            });
            preferences.push(StoredCapabilityPreference {
                capability,
                direction: CapabilityDirection::Inbound,
                state: state_from_bool(inbound),
            });
            if seen {
                snapshot_seen = true;
                snapshot_outbound.push((capability, state_from_bool(peer_outbound)));
                snapshot_inbound.push((capability, state_from_bool(peer_inbound)));
            }
        }
        if preferences.is_empty() {
            return Ok(None);
        }
        Ok(Some(StoredPeerCapabilityPreferences {
            endpoint_id,
            preferences,
            snapshot: snapshot_seen.then_some(StoredPeerCapabilitySnapshot {
                outbound: snapshot_outbound,
                inbound: snapshot_inbound,
            }),
        }))
    }

    fn load_all_peer_capabilities(
        &self,
    ) -> Result<Vec<StoredPeerCapabilityPreferences>, StoreError> {
        let endpoints = self
            .connection()
            .prepare("SELECT DISTINCT endpoint_id FROM peer_capabilities ORDER BY endpoint_id")?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        endpoints
            .into_iter()
            .map(|endpoint| {
                let endpoint_id =
                    EndpointId::from_str(&endpoint).map_err(|error| StoreError::CorruptDevice {
                        endpoint_id: endpoint.clone(),
                        reason: error.to_string(),
                    })?;
                self.load_peer_capabilities(endpoint_id)?.ok_or_else(|| {
                    StoreError::CorruptCapability {
                        reason: format!("capability rows disappeared for {endpoint}"),
                    }
                })
            })
            .collect()
    }

    fn set_peer_capability_preference(
        &self,
        endpoint_id: EndpointId,
        capability: Capability,
        direction: CapabilityDirection,
        state: CapabilityState,
    ) -> Result<(), StoreError> {
        let endpoint = endpoint_id.to_string();
        let enabled = state.is_enabled();
        let column = match direction {
            CapabilityDirection::Outbound => "outbound",
            CapabilityDirection::Inbound => "inbound",
        };
        let mut connection = self.connection();
        let transaction = connection.transaction()?;
        transaction.execute(
            "INSERT INTO peer_capabilities(
                 endpoint_id, capability, outbound, inbound, peer_outbound, peer_inbound
             ) VALUES (?1, ?2, 1, 1, 1, 1)
             ON CONFLICT(endpoint_id, capability) DO NOTHING",
            params![endpoint, capability.id()],
        )?;
        transaction.execute(
            &format!(
                "UPDATE peer_capabilities SET {column} = ?3
                 WHERE endpoint_id = ?1 AND capability = ?2"
            ),
            params![endpoint, capability.id(), enabled],
        )?;
        transaction.commit()?;
        Ok(())
    }

    fn save_peer_capability_snapshot(
        &self,
        endpoint_id: EndpointId,
        outbound: &[(Capability, CapabilityState)],
        inbound: &[(Capability, CapabilityState)],
    ) -> Result<(), StoreError> {
        let endpoint = endpoint_id.to_string();
        let mut connection = self.connection();
        let transaction = connection.transaction()?;
        for capability in [
            Capability::Notifications,
            Capability::Clipboard,
            Capability::Media,
            Capability::Files,
        ] {
            let peer_outbound = outbound
                .iter()
                .find(|(peer_capability, _)| *peer_capability == capability)
                .is_some_and(|(_, state)| state.is_enabled());
            let peer_inbound = inbound
                .iter()
                .find(|(peer_capability, _)| *peer_capability == capability)
                .is_some_and(|(_, state)| state.is_enabled());
            transaction.execute(
                "INSERT INTO peer_capabilities(
                     endpoint_id, capability, outbound, inbound, peer_outbound, peer_inbound, snapshot_seen
                 ) VALUES (?1, ?2, 1, 1, ?3, ?4, 1)
                 ON CONFLICT(endpoint_id, capability) DO UPDATE SET
                     peer_outbound = excluded.peer_outbound,
                     peer_inbound = excluded.peer_inbound,
                     snapshot_seen = 1",
                params![endpoint, capability.id(), peer_outbound, peer_inbound],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    fn load_addresses(&self, endpoint_id: EndpointId) -> Result<Vec<TransportAddr>, StoreError> {
        let endpoint = endpoint_id.to_string();
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT kind, value FROM addresses WHERE endpoint_id = ?1 ORDER BY source, kind, value",
        )?;
        let rows = statement.query_map([&endpoint], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (kind, value) = row?;
            decode_address(kind, &value).map_err(|reason| StoreError::CorruptAddress {
                endpoint_id: endpoint.clone(),
                reason,
            })
        })
        .collect()
    }

    fn load_addresses_from(
        &self,
        endpoint_id: EndpointId,
        source: AddressSource,
    ) -> Result<Vec<TransportAddr>, StoreError> {
        let endpoint = endpoint_id.to_string();
        let connection = self.connection();
        let mut statement = connection.prepare(
            "SELECT kind, value FROM addresses
             WHERE endpoint_id = ?1 AND source = ?2 ORDER BY kind, value",
        )?;
        let rows = statement.query_map(params![endpoint, source.as_str()], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (kind, value) = row?;
            decode_address(kind, &value).map_err(|reason| StoreError::CorruptAddress {
                endpoint_id: endpoint.clone(),
                reason,
            })
        })
        .collect()
    }

    fn add_addresses(
        &self,
        endpoint_id: EndpointId,
        source: AddressSource,
        addresses: &[TransportAddr],
    ) -> Result<(), StoreError> {
        let mut connection = self.connection();
        let transaction = connection.transaction()?;
        for address in addresses {
            let (kind, value) = encode_address(address);
            transaction.execute(
                "INSERT OR IGNORE INTO addresses(endpoint_id, source, kind, value)
                 VALUES (?1, ?2, ?3, ?4)",
                params![endpoint_id.to_string(), source.as_str(), kind, value],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    fn remove_addresses(
        &self,
        endpoint_id: EndpointId,
        source: AddressSource,
        addresses: &[TransportAddr],
    ) -> Result<(), StoreError> {
        let mut connection = self.connection();
        let transaction = connection.transaction()?;
        for address in addresses {
            let (kind, value) = encode_address(address);
            transaction.execute(
                "DELETE FROM addresses
                 WHERE endpoint_id = ?1 AND source = ?2 AND kind = ?3 AND value = ?4",
                params![endpoint_id.to_string(), source.as_str(), kind, value],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }
}

fn encode_vault_access(access: VaultAccess) -> i64 {
    match access {
        VaultAccess::Read => 0,
        VaultAccess::Write => 1,
    }
}

fn decode_vault_access(value: i64) -> Option<VaultAccess> {
    Some(match value {
        0 => VaultAccess::Read,
        1 => VaultAccess::Write,
        _ => return None,
    })
}

fn encode_class(class: DeviceClass) -> i64 {
    match class {
        DeviceClass::Phone => 1,
        DeviceClass::Tablet => 2,
        DeviceClass::Laptop => 3,
        DeviceClass::Desktop => 4,
        DeviceClass::Server => 5,
        DeviceClass::Other => 6,
    }
}

fn decode_capability(id: &str) -> Option<Capability> {
    match id {
        "notifications" => Some(Capability::Notifications),
        "clipboard" => Some(Capability::Clipboard),
        "media" => Some(Capability::Media),
        "files" => Some(Capability::Files),
        _ => None,
    }
}

fn state_from_bool(enabled: bool) -> CapabilityState {
    if enabled {
        CapabilityState::Enabled
    } else {
        CapabilityState::Disabled
    }
}

fn decode_class(value: i64) -> Option<DeviceClass> {
    Some(match value {
        1 => DeviceClass::Phone,
        2 => DeviceClass::Tablet,
        3 => DeviceClass::Laptop,
        4 => DeviceClass::Desktop,
        5 => DeviceClass::Server,
        6 => DeviceClass::Other,
        _ => return None,
    })
}

fn encode_platform(platform: Platform) -> i64 {
    match platform {
        Platform::Android => 1,
        Platform::Linux => 2,
        Platform::Ios => 3,
        Platform::Macos => 4,
        Platform::Windows => 5,
        Platform::Other => 6,
    }
}

fn decode_platform(value: i64) -> Option<Platform> {
    Some(match value {
        1 => Platform::Android,
        2 => Platform::Linux,
        3 => Platform::Ios,
        4 => Platform::Macos,
        5 => Platform::Windows,
        6 => Platform::Other,
        _ => return None,
    })
}

fn encode_address(address: &TransportAddr) -> (i64, String) {
    match address {
        TransportAddr::Relay(value) => (1, value.to_string()),
        TransportAddr::Ip(value) => (2, value.to_string()),
        TransportAddr::Custom(value) => (3, value.to_string()),
        _ => (0, address.to_string()),
    }
}

fn decode_address(kind: i64, value: &str) -> Result<TransportAddr, String> {
    match kind {
        1 => RelayUrl::from_str(value)
            .map(TransportAddr::Relay)
            .map_err(|error| error.to_string()),
        2 => SocketAddr::from_str(value)
            .map(TransportAddr::Ip)
            .map_err(|error| error.to_string()),
        3 => CustomAddr::from_str(value)
            .map(TransportAddr::Custom)
            .map_err(|error| error.to_string()),
        _ => Err(format!("unknown address kind {kind}")),
    }
}
