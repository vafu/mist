use std::sync::Arc;

use async_trait::async_trait;
use mist_core::host::MistFactory;
use mist_sdk::{
    AppConfig, DeviceClass, DeviceInfo, Extension, ExtensionDescriptor, Host, HostError, Platform,
    SecretStore, SecretStoreError, StartupError,
};
use tempfile::TempDir;

#[derive(Debug)]
struct FailingSecretStore;

impl SecretStore for FailingSecretStore {
    fn get(&self, _key: String) -> Result<Option<Vec<u8>>, SecretStoreError> {
        Err(SecretStoreError::Failed {
            reason: "secrets unavailable".to_owned(),
        })
    }

    fn set(&self, _key: String, _value: Vec<u8>) -> Result<(), SecretStoreError> {
        Err(SecretStoreError::Failed {
            reason: "secrets unavailable".to_owned(),
        })
    }

    fn delete(&self, _key: String) -> Result<(), SecretStoreError> {
        Err(SecretStoreError::Failed {
            reason: "secrets unavailable".to_owned(),
        })
    }
}

#[derive(Debug)]
struct FailingExtension;

#[async_trait]
impl Extension for FailingExtension {
    fn descriptor(&self) -> ExtensionDescriptor {
        ExtensionDescriptor {
            id: "failing".to_owned(),
            version: "1".to_owned(),
            channels: Vec::new(),
            protocols: Vec::new(),
        }
    }

    async fn attach(&self, _host: Arc<dyn Host>) -> Result<(), HostError> {
        Err(HostError::Other("boom".to_owned()))
    }
}

fn device() -> DeviceInfo {
    DeviceInfo {
        display_name: "test".to_owned(),
        device_class: DeviceClass::Desktop,
        platform: Platform::Linux,
    }
}

fn config(directory: &str) -> AppConfig {
    AppConfig {
        app_id: "app".to_owned(),
        secret_namespace: "namespace".to_owned(),
        state_directory: directory.to_owned(),
    }
}

#[test]
fn invalid_state_directory_is_a_storage_error() {
    let dir = TempDir::new().unwrap();
    let state_path = dir.path().join("not-a-directory");
    std::fs::write(&state_path, b"file").unwrap();
    let error = MistFactory::new(config(&state_path.to_string_lossy()), device()).unwrap_err();
    assert!(
        matches!(error, StartupError::Storage { .. }),
        "unexpected error: {error:?}"
    );
}

#[tokio::test]
async fn failing_secret_store_is_a_secret_error() {
    let dir = TempDir::new().unwrap();
    let error = MistFactory::new(config(&dir.path().to_string_lossy()), device())
        .unwrap()
        .local_only()
        .secrets(Arc::new(FailingSecretStore))
        .create()
        .await
        .unwrap_err();
    assert!(
        matches!(error, StartupError::Secret { .. }),
        "unexpected error: {error:?}"
    );
}

#[tokio::test]
async fn failing_extension_is_named_in_startup_error() {
    let dir = TempDir::new().unwrap();
    let error = MistFactory::new(config(&dir.path().to_string_lossy()), device())
        .unwrap()
        .local_only()
        .extension(Arc::new(FailingExtension))
        .create()
        .await
        .unwrap_err();
    match error {
        StartupError::Extension { name, reason } => {
            assert_eq!(name, "failing");
            assert!(reason.contains("boom"), "unexpected reason: {reason}");
        }
        other => panic!("unexpected error: {other:?}"),
    }
}
