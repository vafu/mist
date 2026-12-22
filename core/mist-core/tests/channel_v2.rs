use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use mist_core::host::MistFactory;
use mist_sdk::{
    AppConfig, ChannelError, ChannelErrorCode, ChannelHandler, DeviceClass, DeviceInfo, Extension,
    ExtensionDescriptor, Host, HostError, MAX_CHANNEL_FRAME_SIZE, Platform,
};
use tempfile::TempDir;
use tokio::sync::mpsc;

#[derive(Debug)]
struct TestChannelHandler {
    received: mpsc::UnboundedSender<Vec<u8>>,
}

#[async_trait]
impl ChannelHandler for TestChannelHandler {
    async fn handle_frame(&self, _source: String, payload: Vec<u8>) -> Result<(), ChannelError> {
        let _ = self.received.send(payload);
        Ok(())
    }

    async fn handle_request(
        &self,
        _source: String,
        payload: Vec<u8>,
    ) -> Result<Vec<u8>, ChannelError> {
        match payload.as_slice() {
            b"error" => Err(ChannelError::new(ChannelErrorCode::Rejected, "no access")),
            b"large" => Ok(vec![0_u8; MAX_CHANNEL_FRAME_SIZE]),
            b"hang" => std::future::pending().await,
            other => {
                let mut response = b"echo:".to_vec();
                response.extend_from_slice(other);
                Ok(response)
            }
        }
    }
}

#[derive(Debug)]
struct TestChannelExtension {
    received: mpsc::UnboundedSender<Vec<u8>>,
}

#[async_trait]
impl Extension for TestChannelExtension {
    fn descriptor(&self) -> ExtensionDescriptor {
        ExtensionDescriptor {
            id: "test-channel".to_owned(),
            version: "1".to_owned(),
            channels: vec!["test".to_owned()],
            protocols: Vec::new(),
        }
    }

    async fn attach(&self, host: Arc<dyn Host>) -> Result<(), HostError> {
        host.attach_channel(
            "test".to_owned(),
            Arc::new(TestChannelHandler {
                received: self.received.clone(),
            }),
        )
    }
}

fn device(name: &str) -> DeviceInfo {
    DeviceInfo {
        display_name: name.to_owned(),
        device_class: DeviceClass::Desktop,
        platform: Platform::Linux,
    }
}

fn config(directory: &TempDir, name: &str) -> AppConfig {
    AppConfig {
        app_id: format!("channel-test-{name}"),
        secret_namespace: format!("channel-test-{name}"),
        state_directory: directory.path().to_string_lossy().into_owned(),
    }
}

async fn paired_runtimes() -> (
    Arc<mist_core::host::MistRuntime>,
    Arc<mist_core::host::MistRuntime>,
    mpsc::UnboundedReceiver<Vec<u8>>,
) {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let (tx_a, _rx_a) = mpsc::unbounded_channel();
    let (tx_b, rx_b) = mpsc::unbounded_channel();
    let a = MistFactory::new(config(&dir_a, "a"), device("a"))
        .unwrap()
        .local_only()
        .extension(Arc::new(TestChannelExtension { received: tx_a }))
        .create()
        .await
        .unwrap();
    let b = MistFactory::new(config(&dir_b, "b"), device("b"))
        .unwrap()
        .local_only()
        .extension(Arc::new(TestChannelExtension { received: tx_b }))
        .create()
        .await
        .unwrap();
    let offer = a.pairing().initiate().unwrap();
    let waiting = {
        let pairing = a.pairing();
        tokio::spawn(async move { pairing.wait_for_peer().await })
    };
    b.pairing().accept(offer).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    // Keep temp dirs alive by leaking them for the duration of the test.
    std::mem::forget(dir_a);
    std::mem::forget(dir_b);
    (a, b, rx_b)
}

#[tokio::test]
async fn channel_v2_delivers_one_way_and_requests() {
    let (a, b, mut received) = paired_runtimes().await;
    let b_id = b.endpoint_id();

    let response = a
        .host()
        .request(b_id.clone(), "test".to_owned(), b"hello".to_vec())
        .await
        .unwrap();
    assert_eq!(response, b"echo:hello");

    a.host()
        .send(b_id, "test".to_owned(), b"oneway".to_vec(), None)
        .await
        .unwrap();
    let payload = tokio::time::timeout(Duration::from_secs(5), received.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(payload, b"oneway");

    a.shutdown().await.unwrap();
    b.shutdown().await.unwrap();
}

#[tokio::test]
async fn channel_v2_reports_remote_errors_unknown_channels_and_oversize() {
    let (a, b, _received) = paired_runtimes().await;
    let b_id = b.endpoint_id();

    let error = a
        .host()
        .request(b_id.clone(), "test".to_owned(), b"error".to_vec())
        .await
        .unwrap_err();
    match error {
        HostError::RemoteError {
            channel,
            code,
            message,
        } => {
            assert_eq!(channel, "test");
            assert_eq!(code, ChannelErrorCode::Rejected);
            assert_eq!(message, "no access");
        }
        other => panic!("unexpected error: {other:?}"),
    }

    let error = a
        .host()
        .request(b_id.clone(), "missing".to_owned(), Vec::new())
        .await
        .unwrap_err();
    assert!(matches!(error, HostError::UnknownChannel { .. }));

    let error = a
        .host()
        .request(b_id, "test".to_owned(), b"large".to_vec())
        .await
        .unwrap_err();
    match error {
        HostError::RemoteError { code, .. } => assert_eq!(code, ChannelErrorCode::TooLarge),
        other => panic!("unexpected error: {other:?}"),
    }

    a.shutdown().await.unwrap();
    b.shutdown().await.unwrap();
}

#[tokio::test]
async fn channel_request_times_out() {
    let (a, b, _received) = paired_runtimes().await;
    let b_id = b.endpoint_id();
    tokio::time::pause();
    let request = tokio::spawn({
        let host = a.host();
        async move {
            host.request(b_id, "test".to_owned(), b"hang".to_vec())
                .await
        }
    });
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(31)).await;
    let result = tokio::time::timeout(Duration::from_secs(5), request)
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(result, Err(HostError::Timeout { .. })),
        "unexpected: {result:?}"
    );
    a.shutdown().await.unwrap();
    b.shutdown().await.unwrap();
}
