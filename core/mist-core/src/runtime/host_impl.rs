//! [`Host`] implementation backed by the core runtime session.

use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::Arc;

use async_trait::async_trait;
use iroh::EndpointId;
use mist_sdk::{
    ChannelHandler, ChannelHost, ChannelResponse, DeviceInfo, DeviceManager, ExecutorHost, Host,
    HostError, IrohTransportHost, KvHost, ProtocolHandler, SecretHost, decode_channel_response,
};

use crate::protocol::{read_channel_frame, write_channel_frame};
use crate::runtime::Session;
use crate::runtime::outbox::Outbound;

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

fn decode_response(channel: String, response: Vec<u8>) -> Result<Vec<u8>, HostError> {
    match decode_channel_response(&response) {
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

    fn iroh_transport(&self) -> Arc<dyn IrohTransportHost> {
        Arc::clone(&self.transport)
    }
}

#[async_trait]
impl ChannelHost for RuntimeHost {
    fn attach_channel(
        &self,
        name: String,
        handler: Arc<dyn ChannelHandler>,
    ) -> Result<(), HostError> {
        self.session.attach_channel(&name, handler)
    }

    async fn send(
        &self,
        endpoint_id: String,
        channel: String,
        payload: Vec<u8>,
        tag: Option<String>,
    ) -> Result<(), HostError> {
        let endpoint_id = self.paired(&endpoint_id)?;
        self.session.queue_frame(
            endpoint_id,
            Outbound {
                channel,
                payload,
                tag,
            },
        );
        Ok(())
    }

    async fn request(
        &self,
        endpoint_id: String,
        channel: String,
        payload: Vec<u8>,
    ) -> Result<Vec<u8>, HostError> {
        let endpoint_id = self.paired(&endpoint_id)?;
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
        decode_response(channel, response)
    }

    fn cancel_pending(&self, endpoint_id: String, channel: String, tag: String) {
        if let Ok(endpoint_id) = Self::endpoint_id(&endpoint_id) {
            self.session.outbox().cancel(endpoint_id, &channel, &tag);
        }
    }
}

impl KvHost for RuntimeHost {
    fn kv_get(&self, namespace: String, key: String) -> Result<Option<Vec<u8>>, HostError> {
        self.session
            .state_store()
            .kv_get(&namespace, &key)
            .map_err(|error| storage_error(&error))
    }

    fn kv_set(&self, namespace: String, key: String, value: Vec<u8>) -> Result<(), HostError> {
        self.session
            .state_store()
            .kv_set(&namespace, &key, &value)
            .map_err(|error| storage_error(&error))
    }

    fn kv_delete(&self, namespace: String, key: String) -> Result<(), HostError> {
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
        self.session
            .state_store()
            .kv_list(&namespace, &prefix)
            .map_err(|error| storage_error(&error))
    }
}

impl SecretHost for RuntimeHost {
    fn secret_get(&self, key: String) -> Result<Option<Vec<u8>>, HostError> {
        self.session
            .secrets()
            .get(key)
            .map_err(|error| HostError::Secret {
                reason: error.to_string(),
            })
    }

    fn secret_set(&self, key: String, value: Vec<u8>) -> Result<(), HostError> {
        self.session
            .secrets()
            .set(key, value)
            .map_err(|error| HostError::Secret {
                reason: error.to_string(),
            })
    }
}

impl ExecutorHost for RuntimeHost {
    fn spawn(&self, future: Pin<Box<dyn Future<Output = ()> + Send + 'static>>) {
        self.session.executor().spawn(future);
    }

    fn spawn_blocking(&self, task: Box<dyn FnOnce() + Send + 'static>) {
        self.session.executor().spawn_blocking(task);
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
        self.session.attach_protocol(alpn, handler)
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
        assert_eq!(decode_response("files".to_owned(), ok).unwrap(), b"ok");

        let rejected = encode_channel_response(&ChannelResponse::Err(ChannelError::new(
            ChannelErrorCode::Rejected,
            "no access",
        )));
        match decode_response("vault".to_owned(), rejected).unwrap_err() {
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
            decode_response("files".to_owned(), vec![]).unwrap_err(),
            HostError::Transport { .. }
        ));
    }
}
