use mist::{AppConfig, DeviceClass, DeviceInfo, MistFactory, Platform, StartupError};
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
