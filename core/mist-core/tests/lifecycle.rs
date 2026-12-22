use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use mist_core::host::MistFactory;
use mist_sdk::{
    AppConfig, ChannelError, ChannelHandler, DeviceClass, DeviceError, DeviceEventError,
    DeviceInfo, Extension, ExtensionDescriptor, Host, HostError, PairingError, Platform,
    ShutdownError, StartupError,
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

#[derive(Debug)]
struct DummyHandler;

#[async_trait]
impl ChannelHandler for DummyHandler {
    async fn handle_frame(&self, _source: String, _payload: Vec<u8>) -> Result<(), ChannelError> {
        Ok(())
    }
}

#[derive(Debug)]
struct PartialExtension {
    shut_down: Arc<AtomicBool>,
}

#[async_trait]
impl Extension for PartialExtension {
    fn descriptor(&self) -> ExtensionDescriptor {
        ExtensionDescriptor {
            id: "partial".to_owned(),
            version: "1".to_owned(),
            channels: vec!["partial".to_owned()],
            protocols: Vec::new(),
        }
    }

    async fn attach(&self, host: Arc<dyn Host>) -> Result<(), HostError> {
        host.attach_channel("partial".to_owned(), Arc::new(DummyHandler))?;
        Err(HostError::Other("attach failed".to_owned()))
    }

    async fn shutdown(&self) -> Result<(), HostError> {
        self.shut_down.store(true, Ordering::SeqCst);
        Ok(())
    }
}

#[tokio::test]
async fn attach_failure_rolls_back_registrations_and_calls_shutdown() {
    let dir = TempDir::new().unwrap();
    let runtime = MistFactory::new(config(&dir), device())
        .unwrap()
        .local_only()
        .create()
        .await
        .unwrap();
    let shut_down = Arc::new(AtomicBool::new(false));
    let partial = Arc::new(PartialExtension {
        shut_down: Arc::clone(&shut_down),
    });
    let error = runtime.attach_extension(partial).await.unwrap_err();
    assert!(
        matches!(error, HostError::Other(_)),
        "unexpected error: {error:?}"
    );
    assert!(shut_down.load(Ordering::SeqCst));
    // The channel registered before failure was rolled back.
    runtime
        .host()
        .attach_channel("partial".to_owned(), Arc::new(DummyHandler))
        .unwrap();
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn post_shutdown_host_devices_and_pairing_report_closed() {
    let dir = TempDir::new().unwrap();
    let runtime = MistFactory::new(config(&dir), device())
        .unwrap()
        .local_only()
        .create()
        .await
        .unwrap();
    let host = runtime.host();
    let devices = runtime.device_manager();
    let pairing = runtime.pairing();
    let stream = devices.subscribe();
    runtime.shutdown().await.unwrap();

    assert!(matches!(
        host.kv_get("ns".into(), "k".into()),
        Err(HostError::Closed)
    ));
    assert!(matches!(
        host.secret_get("k".into()),
        Err(HostError::Closed)
    ));
    assert!(matches!(
        host.secret_delete("k".into()),
        Err(HostError::Closed)
    ));
    assert!(matches!(
        host.attach_channel("late".into(), Arc::new(DummyHandler)),
        Err(HostError::Closed)
    ));
    assert!(matches!(
        host.send("peer".into(), "late".into(), Vec::new(), None)
            .await,
        Err(HostError::Closed)
    ));
    assert!(matches!(
        host.request("peer".into(), "late".into(), Vec::new()).await,
        Err(HostError::Closed)
    ));
    assert!(matches!(
        devices.select("peer".into(), true),
        Err(DeviceError::Closed)
    ));
    assert!(matches!(
        devices.connect("peer".into()).await,
        Err(DeviceError::Closed)
    ));
    assert!(matches!(
        pairing.initiate(),
        Err(PairingError::RuntimeClosed)
    ));
    assert!(matches!(stream.next().await, Err(DeviceEventError::Closed)));
}

#[tokio::test]
async fn pairing_wait_wakes_with_runtime_closed_on_shutdown() {
    let dir = TempDir::new().unwrap();
    let runtime = MistFactory::new(config(&dir), device())
        .unwrap()
        .local_only()
        .create()
        .await
        .unwrap();
    runtime.pairing().initiate().unwrap();
    let pairing = runtime.pairing();
    let waiting = tokio::spawn(async move { pairing.wait_for_peer().await });
    runtime.shutdown().await.unwrap();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), waiting)
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(result, Err(PairingError::RuntimeClosed)),
        "unexpected result: {result:?}"
    );
}

#[tokio::test]
async fn pairing_cancel_race_does_not_hang() {
    for _ in 0..8 {
        let dir = TempDir::new().unwrap();
        let runtime = MistFactory::new(config(&dir), device())
            .unwrap()
            .local_only()
            .create()
            .await
            .unwrap();
        runtime.pairing().initiate().unwrap();
        let pairing = runtime.pairing();
        let waiting = tokio::spawn(async move { pairing.wait_for_peer().await });
        runtime.pairing().cancel();
        let result = tokio::time::timeout(std::time::Duration::from_secs(2), waiting)
            .await
            .expect("wait_for_peer hung after cancel")
            .unwrap();
        assert!(
            matches!(
                result,
                Err(PairingError::Cancelled | PairingError::NoPendingOffer)
            ),
            "unexpected result: {result:?}"
        );
        runtime.shutdown().await.unwrap();
    }
}

#[test]
fn binding_outside_tokio_returns_executor_error() {
    let dir = TempDir::new().unwrap();
    let factory = MistFactory::new(config(&dir), device())
        .unwrap()
        .local_only();
    let error = poll_block_on(factory.create()).unwrap_err();
    assert!(
        matches!(error, StartupError::Executor { .. }),
        "unexpected error: {error:?}"
    );
}

#[test]
fn explicit_executor_binds_and_shuts_down() {
    let dir = TempDir::new().unwrap();
    let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let handle = tokio_runtime.handle().clone();
    let runtime = tokio_runtime
        .block_on(
            MistFactory::new(config(&dir), device())
                .unwrap()
                .local_only()
                .executor(handle)
                .create(),
        )
        .unwrap();
    tokio_runtime.block_on(runtime.shutdown()).unwrap();
}

fn poll_block_on<F: std::future::Future>(future: F) -> F::Output {
    let waker = std::task::Waker::noop();
    let mut context = std::task::Context::from_waker(waker);
    let mut future = std::pin::pin!(future);
    loop {
        if let std::task::Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
        std::thread::yield_now();
    }
}
