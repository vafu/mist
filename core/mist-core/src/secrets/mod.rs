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
    fn get(&self, key: String) -> Result<Option<Vec<u8>>, SecretStoreError> {
        match self.primary.get(key.clone()) {
            Ok(Some(value)) => {
                let _ = self.fallback.delete(key);
                Ok(Some(value))
            }
            Ok(None) => {
                let value = self.fallback.get(key.clone())?;
                if let Some(bytes) = &value
                    && self.primary.set(key.clone(), bytes.clone()).is_ok()
                {
                    let _ = self.fallback.delete(key);
                }
                Ok(value)
            }
            Err(SecretStoreError::Unavailable { .. }) => self.fallback.get(key),
            Err(error) => Err(error),
        }
    }

    fn set(&self, key: String, value: Vec<u8>) -> Result<(), SecretStoreError> {
        match self.primary.set(key.clone(), value.clone()) {
            Ok(()) => {
                let _ = self.fallback.delete(key);
                Ok(())
            }
            Err(SecretStoreError::Unavailable { .. }) => self.fallback.set(key, value),
            Err(error) => Err(error),
        }
    }

    fn delete(&self, key: String) -> Result<(), SecretStoreError> {
        match self.primary.delete(key.clone()) {
            Ok(()) => {
                let _ = self.fallback.delete(key);
                Ok(())
            }
            Err(SecretStoreError::Unavailable { .. }) => self.fallback.delete(key),
            Err(error) => Err(error),
        }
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
    #[cfg(not(target_os = "linux"))]
    let _ = service;
    fallback
}
