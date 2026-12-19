//! Platform-independent secret storage for device and vault keys.

mod linux;
mod sqlite;

use std::fmt::Debug;
use std::sync::Arc;

use thiserror::Error;

pub(crate) use sqlite::SqliteSecretStore;

/// Secret names stored by the runtime.
pub(crate) const DEVICE_IDENTITY_KEY: &str = "device-identity";

/// Secret name for one vault's symmetric key.
pub(crate) fn vault_key_name(vault_id: &str) -> String {
    format!("vault-key:{vault_id}")
}

#[derive(Debug, Error)]
pub(crate) enum SecretError {
    #[error("secret storage failed: {0}")]
    Storage(#[from] crate::storage::StoreError),
    #[error("platform secret storage failed: {reason}")]
    Platform { reason: String },
}

/// Stores named secret bytes outside the plain `SQLite` state tables.
pub(crate) trait SecretStore: Send + Sync + Debug {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, SecretError>;
    fn set(&self, key: &str, value: &[u8]) -> Result<(), SecretError>;
    fn delete(&self, key: &str) -> Result<(), SecretError>;
}

/// Uses the OS keyring first and the `SQLite` table when the keyring is
/// unavailable or cannot access an entry.
#[derive(Debug)]
pub(crate) struct FallbackSecretStore {
    primary: Arc<dyn SecretStore>,
    fallback: Arc<dyn SecretStore>,
}

impl FallbackSecretStore {
    pub(crate) fn new(primary: Arc<dyn SecretStore>, fallback: Arc<dyn SecretStore>) -> Self {
        Self { primary, fallback }
    }
}

impl SecretStore for FallbackSecretStore {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, SecretError> {
        match self.primary.get(key) {
            Ok(Some(value)) => Ok(Some(value)),
            Ok(None) | Err(_) => self.fallback.get(key),
        }
    }

    fn set(&self, key: &str, value: &[u8]) -> Result<(), SecretError> {
        match self.primary.set(key, value) {
            Ok(()) => {
                let _ = self.fallback.delete(key);
                Ok(())
            }
            Err(_) => self.fallback.set(key, value),
        }
    }

    fn delete(&self, key: &str) -> Result<(), SecretError> {
        let primary = self.primary.delete(key);
        let fallback = self.fallback.delete(key);
        primary.or(fallback)
    }
}

/// Returns the platform secret store: the Linux Secret Service when a D-Bus
/// session is available, otherwise the `SQLite` fallback.
pub(crate) fn platform_secret_store(fallback: Arc<dyn SecretStore>) -> Arc<dyn SecretStore> {
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some()
            && let Some(primary) = linux::SecretServiceStore::open()
        {
            return Arc::new(FallbackSecretStore::new(Arc::new(primary), fallback));
        }
    }
    fallback
}
