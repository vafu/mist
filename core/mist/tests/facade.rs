use std::sync::Arc;

use async_trait::async_trait;
use mist::{
    AppConfig, DeviceClass, DeviceInfo, Extension, ExtensionDescriptor, Host, HostError,
    MistFactory, Platform, StartupError,
};
use tempfile::TempDir;

fn device() -> DeviceInfo {
    DeviceInfo {
        display_name: "facade-test".to_owned(),
        device_class: DeviceClass::Desktop,
        platform: Platform::Linux,
    }
}

#[tokio::test]
async fn facade_only_consumer_builds_a_local_runtime() {
    let dir = TempDir::new().unwrap();
    let config = AppConfig {
        app_id: "facade-app".to_owned(),
        secret_namespace: "facade-namespace".to_owned(),
        state_directory: dir.path().to_string_lossy().into_owned(),
    };
    let runtime = MistFactory::new(config, device())
        .unwrap()
        .local_only()
        .create()
        .await
        .unwrap();
    assert_eq!(runtime.app_id(), "facade-app");
    assert!(!runtime.endpoint_id().is_empty());
    let host = runtime.host();
    assert!(Arc::ptr_eq(&host.device_manager(), &host.device_manager()));
    assert!(dir.path().join("mist.sqlite3").is_file());
    runtime.shutdown().await.unwrap();
}

#[test]
fn facade_classifies_storage_errors() {
    let dir = TempDir::new().unwrap();
    let state_file = dir.path().join("state-file");
    std::fs::write(&state_file, b"not a directory").unwrap();
    let config = AppConfig {
        app_id: "facade-app".to_owned(),
        secret_namespace: "facade-namespace".to_owned(),
        state_directory: state_file.to_string_lossy().into_owned(),
    };
    let error = MistFactory::new(config, device()).unwrap_err();
    assert!(
        matches!(error, StartupError::Storage { .. }),
        "unexpected error: {error:?}"
    );
}

#[derive(Debug)]
struct FacadeExtension;

#[async_trait]
impl Extension for FacadeExtension {
    fn descriptor(&self) -> ExtensionDescriptor {
        ExtensionDescriptor {
            id: "facade-custom".to_owned(),
            version: "1".to_owned(),
            channels: vec!["facade-custom".to_owned()],
            protocols: Vec::new(),
        }
    }

    async fn attach(&self, _host: Arc<dyn Host>) -> Result<(), HostError> {
        Ok(())
    }
}

#[tokio::test]
async fn facade_registers_custom_extension_and_reports_duplicate_ids() {
    let dir = TempDir::new().unwrap();
    let config = AppConfig {
        app_id: "facade-app".to_owned(),
        secret_namespace: "facade-namespace".to_owned(),
        state_directory: dir.path().to_string_lossy().into_owned(),
    };
    let runtime = MistFactory::new(config, device())
        .unwrap()
        .local_only()
        .extension(Arc::new(FacadeExtension))
        .create()
        .await
        .unwrap();
    let error = runtime
        .attach_extension(Arc::new(FacadeExtension))
        .await
        .unwrap_err();
    match error {
        HostError::AlreadyAttached { name } => assert_eq!(name, "facade-custom"),
        other => panic!("unexpected error: {other:?}"),
    }
    runtime.shutdown().await.unwrap();
}
