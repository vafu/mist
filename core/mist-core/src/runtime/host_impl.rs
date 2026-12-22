//! [`Host`] implementation backed by the core runtime session.

use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use iroh::EndpointId;
use mist_sdk::{
    ChannelHandler, ChannelHost, ChannelResponse, DeviceInfo, DeviceManager, ExecutorHost, Host,
    HostError, IrohTransportHost, KvHost, ProtocolHandler, SecretHost, decode_channel_response,
};

use crate::protocol::{read_channel_frame, write_channel_frame};
use crate::runtime::Session;
use crate::runtime::outbox::Outbound;

const CHANNEL_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const CHANNEL_REQUEST_TIMEOUT_MS: u64 = 30_000;

#[derive(Debug)]
pub(crate) struct RuntimeHost {
    session: Arc<Session>,
    devices: Arc<dyn DeviceManager>,
    transport: Arc<dyn IrohTransportHost>,
}

impl RuntimeHost {
    pub(crate) fn new(session: Arc<Session>, devices: Arc<dyn DeviceManager>) -> Self {
        let transport: Arc<dyn IrohTransportHost> = Arc::new(RuntimeIrohTransport {
            session: Arc::clone(&session),
        });
        Self {
            session,
            devices,
            transport,
        }
    }

    fn endpoint_id(raw: &str) -> Result<EndpointId, HostError> {
        EndpointId::from_str(raw).map_err(|error| HostError::InvalidEndpointId {
            reason: error.to_string(),
        })
    }

    fn paired(&self, raw: &str) -> Result<EndpointId, HostError> {
        let endpoint_id = Self::endpoint_id(raw)?;
        if !self.session.contains_device(endpoint_id) {
            return Err(HostError::UnknownDevice {
                endpoint_id: raw.to_owned(),
            });
        }
        Ok(endpoint_id)
    }
}

/// Per-extension host wrapper that scopes registrations to the extension id.
#[derive(Debug)]
pub(crate) struct ExtensionHost {
    inner: Arc<dyn Host>,
    session: Arc<Session>,
    owner: String,
}

impl ExtensionHost {
    pub(crate) fn new(inner: Arc<dyn Host>, session: Arc<Session>, owner: String) -> Self {
        Self {
            inner,
            session,
            owner,
        }
    }
}

impl Host for ExtensionHost {
    fn app_id(&self) -> String {
        self.inner.app_id()
    }

    fn endpoint_id(&self) -> String {
        self.inner.endpoint_id()
    }

    fn device_info(&self) -> DeviceInfo {
        self.inner.device_info()
    }

    fn device_manager(&self) -> Arc<dyn DeviceManager> {
        self.inner.device_manager()
    }

    fn iroh_transport(&self) -> Option<Arc<dyn IrohTransportHost>> {
        let inner = self.inner.iroh_transport()?;
        Some(Arc::new(ScopedTransport {
            inner,
            session: Arc::clone(&self.session),
            owner: self.owner.clone(),
        }))
    }
}

#[async_trait]
impl ChannelHost for ExtensionHost {
    fn attach_channel(
        &self,
        name: String,
        handler: Arc<dyn ChannelHandler>,
    ) -> Result<(), HostError> {
        self.session.attach_channel(&self.owner, &name, handler)
    }

    async fn send(
        &self,
        endpoint_id: String,
        channel: String,
        payload: Vec<u8>,
        tag: Option<String>,
    ) -> Result<(), HostError> {
        self.inner.send(endpoint_id, channel, payload, tag).await
    }

    async fn request(
        &self,
        endpoint_id: String,
        channel: String,
        payload: Vec<u8>,
    ) -> Result<Vec<u8>, HostError> {
        self.inner.request(endpoint_id, channel, payload).await
    }

    fn cancel_pending(&self, endpoint_id: String, channel: String, tag: String) {
        self.inner.cancel_pending(endpoint_id, channel, tag);
    }
}

impl KvHost for ExtensionHost {
    fn kv_get(&self, namespace: String, key: String) -> Result<Option<Vec<u8>>, HostError> {
        self.inner.kv_get(namespace, key)
    }

    fn kv_set(&self, namespace: String, key: String, value: Vec<u8>) -> Result<(), HostError> {
        self.inner.kv_set(namespace, key, value)
    }

    fn kv_delete(&self, namespace: String, key: String) -> Result<(), HostError> {
        self.inner.kv_delete(namespace, key)
    }

    fn kv_list(
        &self,
        namespace: String,
        prefix: String,
    ) -> Result<Vec<(String, Vec<u8>)>, HostError> {
        self.inner.kv_list(namespace, prefix)
    }
}

impl SecretHost for ExtensionHost {
    fn secret_get(&self, key: String) -> Result<Option<Vec<u8>>, HostError> {
        self.inner.secret_get(key)
    }

    fn secret_set(&self, key: String, value: Vec<u8>) -> Result<(), HostError> {
        self.inner.secret_set(key, value)
    }

    fn secret_delete(&self, key: String) -> Result<(), HostError> {
        self.inner.secret_delete(key)
    }
}

impl ExecutorHost for ExtensionHost {
    fn spawn(&self, future: Pin<Box<dyn Future<Output = ()> + Send + 'static>>) {
        self.inner.spawn(future);
    }

    fn spawn_blocking(&self, task: Box<dyn FnOnce() + Send + 'static>) {
        self.inner.spawn_blocking(task);
    }
}

#[derive(Debug)]
struct ScopedTransport {
    inner: Arc<dyn IrohTransportHost>,
    session: Arc<Session>,
    owner: String,
}

impl IrohTransportHost for ScopedTransport {
    fn endpoint(&self) -> iroh::Endpoint {
        self.inner.endpoint()
    }

    fn attach_protocol(
        &self,
        alpn: Vec<u8>,
        handler: Arc<dyn ProtocolHandler>,
    ) -> Result<(), HostError> {
        self.session.attach_protocol(&self.owner, alpn, handler)
    }
}

fn storage_error(error: &crate::storage::StoreError) -> HostError {
    HostError::Storage {
        reason: error.to_string(),
    }
}

fn transport_error(error: impl std::fmt::Display) -> HostError {
    HostError::Transport {
        reason: error.to_string(),
    }
}

fn decode_response(channel: String, response: &[u8]) -> Result<Vec<u8>, HostError> {
    match decode_channel_response(response) {
        Ok(ChannelResponse::Ok(payload)) => Ok(payload),
        Ok(ChannelResponse::Err(error)) => Err(HostError::RemoteError {
            channel,
            code: error.code,
            message: error.message,
        }),
        Err(error) => Err(HostError::Transport {
            reason: format!("invalid channel response: {}", error.message),
        }),
    }
}

impl Host for RuntimeHost {
    fn app_id(&self) -> String {
        self.session.app_id().to_owned()
    }

    fn endpoint_id(&self) -> String {
        self.session.endpoint().id().to_string()
    }

    fn device_info(&self) -> DeviceInfo {
        self.session.device_info().clone()
    }

    fn device_manager(&self) -> Arc<dyn DeviceManager> {
        Arc::clone(&self.devices)
    }

    fn iroh_transport(&self) -> Option<Arc<dyn IrohTransportHost>> {
        Some(Arc::clone(&self.transport))
    }
}

#[async_trait]
impl ChannelHost for RuntimeHost {
    fn attach_channel(
        &self,
        name: String,
        handler: Arc<dyn ChannelHandler>,
    ) -> Result<(), HostError> {
        self.session.lifecycle().check_running()?;
        self.session.attach_channel("direct", &name, handler)
    }

    async fn send(
        &self,
        endpoint_id: String,
        channel: String,
        payload: Vec<u8>,
        tag: Option<String>,
    ) -> Result<(), HostError> {
        self.session.lifecycle().check_running()?;
        if !self.session.channel_registered(&channel) {
            return Err(HostError::UnknownChannel { channel });
        }
        let endpoint_id = self.paired(&endpoint_id)?;
        self.session.queue_frame(
            endpoint_id,
            Outbound {
                channel,
                payload,
                tag,
            },
        )
    }

    async fn request(
        &self,
        endpoint_id: String,
        channel: String,
        payload: Vec<u8>,
    ) -> Result<Vec<u8>, HostError> {
        self.session.lifecycle().check_running()?;
        if !self.session.channel_registered(&channel) {
            return Err(HostError::UnknownChannel { channel });
        }
        let endpoint_id = self.paired(&endpoint_id)?;
        let operation = format!("channel request {channel}");
        let channel_for_decode = channel.clone();
        let result = tokio::time::timeout(CHANNEL_REQUEST_TIMEOUT, async {
            let connection = self
                .session
                .endpoint()
                .connect(endpoint_id, mist_sdk::channel_alpn(&channel).as_slice())
                .await
                .map_err(transport_error)?;
            let (mut send, mut recv) = connection.open_bi().await.map_err(transport_error)?;
            write_channel_frame(&mut send, &payload)
                .await
                .map_err(transport_error)?;
            send.finish().map_err(transport_error)?;
            let response = read_channel_frame(&mut recv)
                .await
                .map_err(transport_error)?;
            connection.close(0u32.into(), b"request complete");
            Ok::<Vec<u8>, HostError>(response)
        })
        .await
        .map_err(|_| HostError::Timeout {
            operation,
            timeout_ms: CHANNEL_REQUEST_TIMEOUT_MS,
        })??;
        decode_response(channel_for_decode, &result)
    }

    fn cancel_pending(&self, endpoint_id: String, channel: String, tag: String) {
        if let Ok(endpoint_id) = Self::endpoint_id(&endpoint_id) {
            self.session.outbox().cancel(endpoint_id, &channel, &tag);
        }
    }
}

impl KvHost for RuntimeHost {
    fn kv_get(&self, namespace: String, key: String) -> Result<Option<Vec<u8>>, HostError> {
        self.session.lifecycle().check_running()?;
        self.session
            .state_store()
            .kv_get(&namespace, &key)
            .map_err(|error| storage_error(&error))
    }

    fn kv_set(&self, namespace: String, key: String, value: Vec<u8>) -> Result<(), HostError> {
        self.session.lifecycle().check_running()?;
        self.session
            .state_store()
            .kv_set(&namespace, &key, &value)
            .map_err(|error| storage_error(&error))
    }

    fn kv_delete(&self, namespace: String, key: String) -> Result<(), HostError> {
        self.session.lifecycle().check_running()?;
        self.session
            .state_store()
            .kv_delete(&namespace, &key)
            .map_err(|error| storage_error(&error))
    }

    fn kv_list(
        &self,
        namespace: String,
        prefix: String,
    ) -> Result<Vec<(String, Vec<u8>)>, HostError> {
        self.session.lifecycle().check_running()?;
        self.session
            .state_store()
            .kv_list(&namespace, &prefix)
            .map_err(|error| storage_error(&error))
    }
}

impl SecretHost for RuntimeHost {
    fn secret_get(&self, key: String) -> Result<Option<Vec<u8>>, HostError> {
        self.session.lifecycle().check_running()?;
        self.session
            .secrets()
            .get(key)
            .map_err(|error| HostError::Secret {
                reason: error.to_string(),
            })
    }

    fn secret_set(&self, key: String, value: Vec<u8>) -> Result<(), HostError> {
        self.session.lifecycle().check_running()?;
        self.session
            .secrets()
            .set(key, value)
            .map_err(|error| HostError::Secret {
                reason: error.to_string(),
            })
    }

    fn secret_delete(&self, key: String) -> Result<(), HostError> {
        self.session.lifecycle().check_running()?;
        self.session
            .secrets()
            .delete(key)
            .map_err(|error| HostError::Secret {
                reason: error.to_string(),
            })
    }
}

impl ExecutorHost for RuntimeHost {
    fn spawn(&self, future: Pin<Box<dyn Future<Output = ()> + Send + 'static>>) {
        if self.session.lifecycle().is_running() {
            self.session.executor().spawn(future);
        }
    }

    fn spawn_blocking(&self, task: Box<dyn FnOnce() + Send + 'static>) {
        if self.session.lifecycle().is_running() {
            self.session.executor().spawn_blocking(task);
        }
    }
}

#[derive(Debug)]
struct RuntimeIrohTransport {
    session: Arc<Session>,
}

impl IrohTransportHost for RuntimeIrohTransport {
    fn endpoint(&self) -> iroh::Endpoint {
        self.session.endpoint().clone()
    }

    fn attach_protocol(
        &self,
        alpn: Vec<u8>,
        handler: Arc<dyn ProtocolHandler>,
    ) -> Result<(), HostError> {
        self.session.lifecycle().check_running()?;
        self.session.attach_protocol("direct", alpn, handler)
    }
}

#[cfg(test)]
mod tests {
    use super::decode_response;
    use mist_sdk::{
        ChannelError, ChannelErrorCode, ChannelResponse, HostError, encode_channel_response,
    };

    #[test]
    fn decode_response_distinguishes_payload_and_remote_error() {
        let ok = encode_channel_response(&ChannelResponse::Ok(b"ok".to_vec()));
        assert_eq!(decode_response("files".to_owned(), &ok).unwrap(), b"ok");

        let rejected = encode_channel_response(&ChannelResponse::Err(ChannelError::new(
            ChannelErrorCode::Rejected,
            "no access",
        )));
        match decode_response("vault".to_owned(), &rejected).unwrap_err() {
            HostError::RemoteError {
                channel,
                code,
                message,
            } => {
                assert_eq!(channel, "vault");
                assert_eq!(code, ChannelErrorCode::Rejected);
                assert_eq!(message, "no access");
            }
            other => panic!("unexpected error: {other:?}"),
        }

        assert!(matches!(
            decode_response("files".to_owned(), &[]).unwrap_err(),
            HostError::Transport { .. }
        ));
    }
}
