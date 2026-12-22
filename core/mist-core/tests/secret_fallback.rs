use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use mist_core::host::MistFactory;
use mist_sdk::{AppConfig, DeviceClass, DeviceInfo, Platform, SecretStore, SecretStoreError};
use tempfile::TempDir;

#[derive(Debug, Default)]
struct MemorySecretStore {
    entries: Mutex<HashMap<String, Vec<u8>>>,
}

impl SecretStore for MemorySecretStore {
    fn get(&self, key: String) -> Result<Option<Vec<u8>>, SecretStoreError> {
        Ok(self
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .cloned())
    }

    fn set(&self, key: String, value: Vec<u8>) -> Result<(), SecretStoreError> {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, value);
        Ok(())
    }

    fn delete(&self, key: String) -> Result<(), SecretStoreError> {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&key);
        Ok(())
    }
}

#[derive(Debug)]
struct FailingSecretStore;

impl SecretStore for FailingSecretStore {
    fn get(&self, _key: String) -> Result<Option<Vec<u8>>, SecretStoreError> {
        Err(SecretStoreError::Unavailable {
            reason: "keystore unavailable".to_owned(),
        })
    }

    fn set(&self, _key: String, _value: Vec<u8>) -> Result<(), SecretStoreError> {
        Err(SecretStoreError::Unavailable {
            reason: "keystore unavailable".to_owned(),
        })
    }

    fn delete(&self, _key: String) -> Result<(), SecretStoreError> {
        Err(SecretStoreError::Unavailable {
            reason: "keystore unavailable".to_owned(),
        })
    }
}

fn device(name: &str) -> DeviceInfo {
    DeviceInfo {
        display_name: name.to_owned(),
        device_class: DeviceClass::Phone,
        platform: Platform::Android,
    }
}

fn config(directory: &TempDir) -> AppConfig {
    AppConfig {
        app_id: "io.github.vafu.mist".to_owned(),
        secret_namespace: "test-namespace".to_owned(),
        state_directory: directory.path().to_string_lossy().into_owned(),
    }
}

#[tokio::test]
async fn failing_primary_store_falls_back_to_sqlite() {
    let dir = TempDir::new().unwrap();
    let runtime = MistFactory::new(config(&dir), device("android"))
        .unwrap()
        .local_only()
        .secrets_with_fallback(Arc::new(FailingSecretStore))
        .create()
        .await
        .unwrap();

    let identity = runtime
        .host()
        .secret_get("device-identity".to_owned())
        .unwrap()
        .unwrap();
    assert_eq!(identity.len(), 32);
    runtime
        .host()
        .secret_set("vault-key:test".to_owned(), b"vault-secret".to_vec())
        .unwrap();
    assert_eq!(
        runtime
            .host()
            .secret_get("vault-key:test".to_owned())
            .unwrap(),
        Some(b"vault-secret".to_vec())
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn existing_sqlite_secrets_migrate_to_primary_and_are_deleted() {
    let dir = TempDir::new().unwrap();
    let first = MistFactory::new(config(&dir), device("android"))
        .unwrap()
        .local_only()
        .create()
        .await
        .unwrap();
    let original_endpoint = first.endpoint_id();
    first
        .host()
        .secret_set("vault-key:test".to_owned(), b"vault-secret".to_vec())
        .unwrap();
    first.shutdown().await.unwrap();

    let primary = Arc::new(MemorySecretStore::default());
    let second = MistFactory::new(config(&dir), device("android"))
        .unwrap()
        .local_only()
        .secrets_with_fallback(primary.clone())
        .create()
        .await
        .unwrap();
    assert_eq!(second.endpoint_id(), original_endpoint);
    assert_eq!(
        second
            .host()
            .secret_get("vault-key:test".to_owned())
            .unwrap(),
        Some(b"vault-secret".to_vec())
    );
    assert!(primary.get("device-identity".to_owned()).unwrap().is_some());
    assert_eq!(
        primary.get("vault-key:test".to_owned()).unwrap(),
        Some(b"vault-secret".to_vec())
    );
    second.shutdown().await.unwrap();

    // The identities were migrated out of SQLite: a fresh primary store with
    // the same state directory starts with no identity and no vault secret.
    let third = MistFactory::new(config(&dir), device("android"))
        .unwrap()
        .local_only()
        .secrets(Arc::new(MemorySecretStore::default()))
        .create()
        .await
        .unwrap();
    assert_ne!(third.endpoint_id(), original_endpoint);
    assert!(
        third
            .host()
            .secret_get("vault-key:test".to_owned())
            .unwrap()
            .is_none()
    );
    third.shutdown().await.unwrap();
}

#[derive(Debug)]
struct CorruptSecretStore;

impl SecretStore for CorruptSecretStore {
    fn get(&self, _key: String) -> Result<Option<Vec<u8>>, SecretStoreError> {
        Err(SecretStoreError::Corrupt {
            reason: "keystore key permanently invalidated".to_owned(),
        })
    }

    fn set(&self, _key: String, _value: Vec<u8>) -> Result<(), SecretStoreError> {
        Err(SecretStoreError::Corrupt {
            reason: "keystore key permanently invalidated".to_owned(),
        })
    }

    fn delete(&self, _key: String) -> Result<(), SecretStoreError> {
        Err(SecretStoreError::Corrupt {
            reason: "keystore key permanently invalidated".to_owned(),
        })
    }
}

#[tokio::test]
async fn unavailable_primary_reuses_existing_sqlite_identity() {
    let dir = TempDir::new().unwrap();
    let first = MistFactory::new(config(&dir), device("android"))
        .unwrap()
        .local_only()
        .create()
        .await
        .unwrap();
    let original = first.endpoint_id();
    first.shutdown().await.unwrap();

    let second = MistFactory::new(config(&dir), device("android"))
        .unwrap()
        .local_only()
        .secrets_with_fallback(Arc::new(FailingSecretStore))
        .create()
        .await
        .unwrap();
    assert_eq!(second.endpoint_id(), original);
    second.shutdown().await.unwrap();
}

#[tokio::test]
async fn corrupt_primary_fails_startup_without_rotating_identity() {
    let dir = TempDir::new().unwrap();
    let first = MistFactory::new(config(&dir), device("android"))
        .unwrap()
        .local_only()
        .create()
        .await
        .unwrap();
    let original = first.endpoint_id();
    first.shutdown().await.unwrap();

    let error = MistFactory::new(config(&dir), device("android"))
        .unwrap()
        .local_only()
        .secrets_with_fallback(Arc::new(CorruptSecretStore))
        .create()
        .await
        .unwrap_err();
    assert!(
        matches!(error, mist_sdk::StartupError::Secret { .. }),
        "unexpected error: {error:?}"
    );

    let third = MistFactory::new(config(&dir), device("android"))
        .unwrap()
        .local_only()
        .create()
        .await
        .unwrap();
    assert_eq!(third.endpoint_id(), original);
    third.shutdown().await.unwrap();
}

#[tokio::test]
async fn missing_identity_with_trusted_devices_is_rejected() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let a = MistFactory::new(config(&dir_a), device("a"))
        .unwrap()
        .local_only()
        .create()
        .await
        .unwrap();
    let b = MistFactory::new(config(&dir_b), device("b"))
        .unwrap()
        .local_only()
        .create()
        .await
        .unwrap();
    let offer = a.pairing().initiate().unwrap();
    let waiting = {
        let pairing = a.pairing();
        tokio::spawn(async move { pairing.wait_for_peer().await })
    };
    b.pairing().accept(offer).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), waiting)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    a.shutdown().await.unwrap();
    b.shutdown().await.unwrap();

    let error = MistFactory::new(config(&dir_a), device("a"))
        .unwrap()
        .local_only()
        .secrets(Arc::new(MemorySecretStore::default()))
        .create()
        .await
        .unwrap_err();
    assert!(
        matches!(error, mist_sdk::StartupError::Secret { .. }),
        "unexpected error: {error:?}"
    );
}
