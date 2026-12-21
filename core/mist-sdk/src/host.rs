use std::fmt::Debug;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use async_trait::async_trait;
use thiserror::Error;

use crate::{ChannelHandler, DeviceInfo, DeviceManager, ProtocolHandler};

/// Failure while an extension calls into the runtime host.
#[derive(Debug, Error)]
pub enum HostError {
    #[error("invalid endpoint ID: {reason}")]
    InvalidEndpointId { reason: String },
    #[error("unknown paired device {endpoint_id}")]
    UnknownDevice { endpoint_id: String },
    #[error("no device is selected")]
    NoSelectedDevices,
    #[error("device {endpoint_id} is disconnected")]
    Disconnected { endpoint_id: String },
    #[error("transport failed: {reason}")]
    Transport { reason: String },
    #[error("the Mist runtime is closed")]
    Closed,
    #[error("extension {name} is already attached")]
    AlreadyAttached { name: String },
    #[error("storage failed: {reason}")]
    Storage { reason: String },
    #[error("secret storage failed: {reason}")]
    Secret { reason: String },
    #[error("failed to run work on the Mist native executor: {reason}")]
    Executor { reason: String },
    #[error("{0}")]
    Other(String),
}

/// Runtime services available to extensions.
///
/// All network and persistence operations of an extension go through this
/// trait; the runtime never decodes extension channel payloads and knows
/// nothing about specific extension protocols. Extensions communicate through
/// named channels ([`Host::attach_channel`]) or raw transport protocols
/// ([`Host::attach_protocol`]).
#[async_trait]
pub trait Host: Send + Sync + Debug {
    /// Returns the embedding application identifier from [`crate::AppConfig`].
    fn app_id(&self) -> String;

    /// Returns the stable local endpoint identifier.
    fn endpoint_id(&self) -> String;

    /// Returns user-visible information about this device.
    fn device_info(&self) -> DeviceInfo;

    /// Returns the shared paired-device manager.
    fn device_manager(&self) -> Arc<dyn DeviceManager>;

    /// Returns the Iroh endpoint owned by the runtime.
    ///
    /// Extensions that need to serve their own ALPN protocols clone this
    /// handle and register a [`ProtocolHandler`] via [`Host::attach_protocol`].
    fn endpoint(&self) -> iroh::Endpoint;

    /// Registers the handler for channel `name` and enables its ALPN.
    ///
    /// # Errors
    ///
    /// Returns an error when the name is invalid or already registered.
    fn attach_channel(
        &self,
        name: String,
        handler: Arc<dyn ChannelHandler>,
    ) -> Result<(), HostError>;

    /// Registers a raw protocol handler for `alpn` and enables it on the
    /// local endpoint.
    ///
    /// Incoming connections on `alpn` are only dispatched after the remote
    /// endpoint is a trusted, paired device.
    ///
    /// # Errors
    ///
    /// Returns an error when the ALPN is invalid or already registered.
    fn attach_protocol(
        &self,
        alpn: Vec<u8>,
        handler: Arc<dyn ProtocolHandler>,
    ) -> Result<(), HostError>;

    /// Queues a one-way frame on `channel` for the paired device `endpoint_id`.
    ///
    /// Messages are delivered in order once the device is connected.
    ///
    /// # Errors
    ///
    /// Returns an error when the target is invalid or not paired.
    async fn send(
        &self,
        endpoint_id: String,
        channel: String,
        payload: Vec<u8>,
        tag: Option<String>,
    ) -> Result<(), HostError>;

    /// Sends a one-way frame on `channel` immediately to a connected device.
    ///
    /// # Errors
    ///
    /// Returns an error when the device is disconnected or the send fails.
    async fn send_immediate(
        &self,
        endpoint_id: String,
        channel: String,
        payload: Vec<u8>,
    ) -> Result<(), HostError>;

    /// Sends a request frame on `channel` and returns the peer's response.
    ///
    /// # Errors
    ///
    /// Returns an error when the device is unreachable or the peer rejects it.
    async fn request(
        &self,
        endpoint_id: String,
        channel: String,
        payload: Vec<u8>,
    ) -> Result<Vec<u8>, HostError>;

    /// Drops queued frames for `endpoint_id` on `channel` carrying `tag`.
    fn cancel_pending(&self, endpoint_id: String, channel: String, tag: String);

    /// Reads `key` from the extension's persistent namespace `namespace`.
    ///
    /// # Errors
    ///
    /// Returns an error when storage cannot be read.
    fn kv_get(&self, namespace: String, key: String) -> Result<Option<Vec<u8>>, HostError>;

    /// Writes `key` in the extension's persistent namespace `namespace`.
    ///
    /// # Errors
    ///
    /// Returns an error when storage cannot be written.
    fn kv_set(&self, namespace: String, key: String, value: Vec<u8>) -> Result<(), HostError>;

    /// Deletes `key` from the extension's persistent namespace `namespace`.
    ///
    /// # Errors
    ///
    /// Returns an error when storage cannot be written.
    fn kv_delete(&self, namespace: String, key: String) -> Result<(), HostError>;

    /// Lists entries in `namespace` whose key starts with `prefix`.
    ///
    /// # Errors
    ///
    /// Returns an error when storage cannot be read.
    fn kv_list(
        &self,
        namespace: String,
        prefix: String,
    ) -> Result<Vec<(String, Vec<u8>)>, HostError>;

    /// Reads secret `key`.
    ///
    /// # Errors
    ///
    /// Returns an error when secret storage cannot be read.
    fn secret_get(&self, key: String) -> Result<Option<Vec<u8>>, HostError>;

    /// Writes secret `key`.
    ///
    /// # Errors
    ///
    /// Returns an error when secret storage cannot be written.
    fn secret_set(&self, key: String, value: Vec<u8>) -> Result<(), HostError>;

    /// Deletes secret `key`.
    ///
    /// # Errors
    ///
    /// Returns an error when secret storage cannot be written.
    fn secret_delete(&self, key: String) -> Result<(), HostError>;

    /// Spawns an asynchronous task on the shared native executor.
    fn spawn(&self, future: Pin<Box<dyn Future<Output = ()> + Send + 'static>>);

    /// Spawns a blocking task on the shared native executor.
    fn spawn_blocking(&self, task: Box<dyn FnOnce() + Send + 'static>);
}
