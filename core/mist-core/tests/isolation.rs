use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use mist_core::host::MistFactory;
use mist_sdk::{AppConfig, DeviceClass, DeviceInfo, Platform, SecretStore, SecretStoreError};
use tempfile::TempDir;

#[derive(Clone, Debug, Default)]
struct MemorySecretStore {
    entries: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

impl MemorySecretStore {
    fn snapshot(&self) -> HashMap<String, Vec<u8>> {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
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

fn device(name: &str) -> DeviceInfo {
    DeviceInfo {
        display_name: name.to_owned(),
        device_class: DeviceClass::Desktop,
        platform: Platform::Linux,
    }
}

fn config(app_id: &str, namespace: &str, directory: &TempDir) -> AppConfig {
    AppConfig {
        app_id: app_id.to_owned(),
        secret_namespace: namespace.to_owned(),
        state_directory: directory.path().to_string_lossy().into_owned(),
    }
}

#[tokio::test]
async fn injected_stores_isolate_identities_state_and_secrets() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let store_a = Arc::new(MemorySecretStore::default());
    let store_b = Arc::new(MemorySecretStore::default());

    let runtime_a = MistFactory::new(config("app-a", "namespace-a", &dir_a), device("a"))
        .unwrap()
        .local_only()
        .secrets(store_a.clone())
        .create()
        .await
        .unwrap();
    let runtime_b = MistFactory::new(config("app-b", "namespace-b", &dir_b), device("b"))
        .unwrap()
        .local_only()
        .secrets(store_b.clone())
        .create()
        .await
        .unwrap();

    assert_eq!(runtime_a.app_id(), "app-a");
    assert_eq!(runtime_b.app_id(), "app-b");
    assert_ne!(runtime_a.endpoint_id(), runtime_b.endpoint_id());

    // Each runtime persists its own state database below its own state dir.
    assert!(dir_a.path().join("mist.sqlite3").is_file());
    assert!(dir_b.path().join("mist.sqlite3").is_file());
    assert_ne!(dir_a.path(), dir_b.path());

    // Each injected store receives its own device identity.
    let snapshot_a = store_a.snapshot();
    let snapshot_b = store_b.snapshot();
    let identity_a = snapshot_a.get("device-identity").unwrap();
    let identity_b = snapshot_b.get("device-identity").unwrap();
    assert_eq!(identity_a.len(), 32);
    assert_eq!(identity_b.len(), 32);
    assert_ne!(identity_a, identity_b);

    // Extension secrets are scoped to the runtime's own store.
    runtime_a
        .host()
        .secret_set("shared-key".to_owned(), b"from-a".to_vec())
        .unwrap();
    assert!(
        runtime_b
            .host()
            .secret_get("shared-key".to_owned())
            .unwrap()
            .is_none()
    );
    runtime_b
        .host()
        .secret_set("shared-key".to_owned(), b"from-b".to_vec())
        .unwrap();
    assert_eq!(
        runtime_a
            .host()
            .secret_get("shared-key".to_owned())
            .unwrap(),
        Some(b"from-a".to_vec())
    );
    assert_eq!(
        runtime_b
            .host()
            .secret_get("shared-key".to_owned())
            .unwrap(),
        Some(b"from-b".to_vec())
    );
    assert_eq!(
        store_a.get("shared-key".to_owned()).unwrap(),
        Some(b"from-a".to_vec())
    );
    assert_eq!(
        store_b.get("shared-key".to_owned()).unwrap(),
        Some(b"from-b".to_vec())
    );

    runtime_a.shutdown().await.unwrap();
    runtime_b.shutdown().await.unwrap();
}
