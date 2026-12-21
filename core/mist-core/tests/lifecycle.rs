use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use mist_core::host::MistFactory;
use mist_sdk::{
    AppConfig, DeviceClass, DeviceInfo, Extension, ExtensionDescriptor, Host, HostError, Platform,
    ShutdownError,
};
use tempfile::TempDir;

#[derive(Debug)]
struct TestExtension {
    id: &'static str,
    fail_shutdown: bool,
    shutdown_called: Arc<AtomicBool>,
}

impl TestExtension {
    fn new(id: &'static str) -> Arc<Self> {
        Arc::new(Self {
            id,
            fail_shutdown: false,
            shutdown_called: Arc::new(AtomicBool::new(false)),
        })
    }

    fn failing_shutdown(id: &'static str) -> Arc<Self> {
        Arc::new(Self {
            id,
            fail_shutdown: true,
            shutdown_called: Arc::new(AtomicBool::new(false)),
        })
    }
}

#[async_trait]
impl Extension for TestExtension {
    fn descriptor(&self) -> ExtensionDescriptor {
        ExtensionDescriptor {
            id: self.id.to_owned(),
            version: "1".to_owned(),
            channels: Vec::new(),
            protocols: Vec::new(),
        }
    }

    async fn attach(&self, _host: Arc<dyn Host>) -> Result<(), HostError> {
        Ok(())
    }

    async fn shutdown(&self) -> Result<(), HostError> {
        self.shutdown_called.store(true, Ordering::SeqCst);
        if self.fail_shutdown {
            Err(HostError::Other("shutdown boom".to_owned()))
        } else {
            Ok(())
        }
    }
}

fn device() -> DeviceInfo {
    DeviceInfo {
        display_name: "test".to_owned(),
        device_class: DeviceClass::Desktop,
        platform: Platform::Linux,
    }
}

fn config(directory: &TempDir) -> AppConfig {
    AppConfig {
        app_id: "app".to_owned(),
        secret_namespace: "namespace".to_owned(),
        state_directory: directory.path().to_string_lossy().into_owned(),
    }
}

#[tokio::test]
async fn duplicate_extension_attach_is_rejected() {
    let dir = TempDir::new().unwrap();
    let runtime = MistFactory::new(config(&dir), device())
        .unwrap()
        .local_only()
        .create()
        .await
        .unwrap();
    runtime
        .attach_extension(TestExtension::new("duplicate"))
        .await
        .unwrap();
    let error = runtime
        .attach_extension(TestExtension::new("duplicate"))
        .await
        .unwrap_err();
    match error {
        HostError::AlreadyAttached { name } => assert_eq!(name, "duplicate"),
        other => panic!("unexpected error: {other:?}"),
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn attach_after_shutdown_is_rejected_and_shutdown_is_idempotent() {
    let dir = TempDir::new().unwrap();
    let runtime = MistFactory::new(config(&dir), device())
        .unwrap()
        .local_only()
        .create()
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    let error = runtime
        .attach_extension(TestExtension::new("late"))
        .await
        .unwrap_err();
    assert!(
        matches!(error, HostError::Closed),
        "unexpected error: {error:?}"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn shutdown_reports_failures_and_still_shuts_down_other_extensions() {
    let dir = TempDir::new().unwrap();
    let good = TestExtension::new("good");
    let bad = TestExtension::failing_shutdown("bad");
    let runtime = MistFactory::new(config(&dir), device())
        .unwrap()
        .local_only()
        .extension(good.clone())
        .extension(bad.clone())
        .create()
        .await
        .unwrap();
    let error = runtime.shutdown().await.unwrap_err();
    match error {
        ShutdownError::Extension { reason } => {
            assert!(reason.contains("bad"), "unexpected reason: {reason}");
            assert!(
                reason.contains("shutdown boom"),
                "unexpected reason: {reason}"
            );
        }
    }
    assert!(good.shutdown_called.load(Ordering::SeqCst));
    assert!(bad.shutdown_called.load(Ordering::SeqCst));
}
