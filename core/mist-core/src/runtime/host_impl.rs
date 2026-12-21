//! [`Host`] implementation backed by the core runtime session.

use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::Arc;

use async_trait::async_trait;
use iroh::EndpointId;
use mist_sdk::{
    ChannelHandler, DeviceInfo, DeviceManager, Host, HostError, IrohTransportHost, ProtocolHandler,
};

use crate::device::RuntimeDeviceManager;
use crate::protocol::{read_channel_frame, write_channel_frame};
use crate::runtime::Session;
use crate::runtime::outbox::Outbound;

#[derive(Debug)]
pub(crate) struct RuntimeHost {
    session: Arc<Session>,
    transport: Arc<dyn IrohTransportHost>,
}

impl RuntimeHost {
    pub(crate) fn new(session: Arc<Session>) -> Self {
        let transport: Arc<dyn IrohTransportHost> = Arc::new(RuntimeIrohTransport {
            session: Arc::clone(&session),
        });
        Self { session, transport }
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

#[async_trait]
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
        Arc::new(RuntimeDeviceManager::new(Arc::clone(&self.session)))
    }

    fn iroh_transport(&self) -> Arc<dyn IrohTransportHost> {
        Arc::clone(&self.transport)
    }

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

    async fn send_immediate(
        &self,
        endpoint_id: String,
        channel: String,
        payload: Vec<u8>,
    ) -> Result<(), HostError> {
        let endpoint_id = self.paired(&endpoint_id)?;
        let connection = self
            .session
            .endpoint()
            .connect(endpoint_id, mist_sdk::channel_alpn(&channel).as_slice())
            .await
            .map_err(transport_error)?;
        let mut stream = connection.open_uni().await.map_err(transport_error)?;
        write_channel_frame(&mut stream, &payload)
            .await
            .map_err(transport_error)?;
        stream.finish().map_err(transport_error)?;
        connection.close(0u32.into(), b"frame sent");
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
        Ok(response)
    }

    fn cancel_pending(&self, endpoint_id: String, channel: String, tag: String) {
        if let Ok(endpoint_id) = Self::endpoint_id(&endpoint_id) {
            self.session.outbox().cancel(endpoint_id, &channel, &tag);
        }
    }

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

    fn secret_delete(&self, key: String) -> Result<(), HostError> {
        self.session
            .secrets()
            .delete(key)
            .map_err(|error| HostError::Secret {
                reason: error.to_string(),
            })
    }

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
