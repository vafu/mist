//! Platform-independent secret storage for device and extension secrets.

#[cfg(target_os = "linux")]
mod linux;
mod sqlite;

use std::fmt::Debug;
use std::sync::Arc;

use mist_sdk::{SecretStore, SecretStoreError};
pub(crate) use sqlite::SqliteSecretStore;

/// Secret names stored by the runtime.
pub(crate) const DEVICE_IDENTITY_KEY: &str = "device-identity";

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
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, SecretStoreError> {
        match self.primary.get(key) {
            Ok(Some(value)) => Ok(Some(value)),
            Ok(None) | Err(_) => self.fallback.get(key),
        }
    }

    fn set(&self, key: &str, value: &[u8]) -> Result<(), SecretStoreError> {
        match self.primary.set(key, value) {
            Ok(()) => {
                let _ = self.fallback.delete(key);
                Ok(())
            }
            Err(_) => self.fallback.set(key, value),
        }
    }

    fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
        let primary = self.primary.delete(key);
        let fallback = self.fallback.delete(key);
        primary.or(fallback)
    }
}

/// Returns the platform secret store: the Linux Secret Service under `service`
/// when a D-Bus session is available, otherwise the `SQLite` fallback.
pub(crate) fn platform_secret_store(
    fallback: Arc<dyn SecretStore>,
    service: &str,
) -> Arc<dyn SecretStore> {
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some()
            && let Some(primary) = linux::SecretServiceStore::open(service)
        {
            return Arc::new(FallbackSecretStore::new(Arc::new(primary), fallback));
        }
    }
    fallback
}
