use std::fmt::Debug;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use async_trait::async_trait;
use thiserror::Error;

use crate::{ChannelErrorCode, ChannelHandler, DeviceInfo, DeviceManager};

/// Failure while an extension calls into the runtime host.
#[derive(Debug, Error)]
pub enum HostError {
    #[error("invalid endpoint ID: {reason}")]
    InvalidEndpointId { reason: String },
    #[error("unknown paired device {endpoint_id}")]
    UnknownDevice { endpoint_id: String },
    #[error("no device is selected")]
    NoSelectedDevices,
    #[error("transport failed: {reason}")]
    Transport { reason: String },
    #[error("the Mist runtime is closed")]
    Closed,
    #[error("extension {name} is already attached")]
    AlreadyAttached { name: String },
    #[error("invalid extension descriptor {name}: {reason}")]
    InvalidDescriptor { name: String, reason: String },
    #[error("unknown channel {channel}")]
    UnknownChannel { channel: String },
    #[error("{operation} timed out after {timeout_ms} ms")]
    Timeout { operation: String, timeout_ms: u64 },
    #[error("channel {channel} request failed ({code:?}): {message}")]
    RemoteError {
        channel: String,
        code: ChannelErrorCode,
        message: String,
    },
    #[error("outbox for {endpoint_id} is full: {reason}")]
    OutboxFull { endpoint_id: String, reason: String },
    #[error("storage failed: {reason}")]
    Storage { reason: String },
    #[error("secret storage failed: {reason}")]
    Secret { reason: String },
    #[error("{0}")]
    Other(String),
}

/// Channel/transport-neutral messaging operations available to extensions.
#[async_trait]
pub trait ChannelHost: Send + Sync + Debug {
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
}

/// Namespaced persistent key/value storage available to extensions.
pub trait KvHost: Send + Sync + Debug {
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
}

/// Secret storage available to extensions.
pub trait SecretHost: Send + Sync + Debug {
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
}

/// Task-spawning capability backed by the runtime's executor.
pub trait ExecutorHost: Send + Sync + Debug {
    /// Spawns an asynchronous task on the runtime executor.
    fn spawn(&self, future: Pin<Box<dyn Future<Output = ()> + Send + 'static>>);

    /// Spawns a blocking task on the runtime executor.
    fn spawn_blocking(&self, task: Box<dyn FnOnce() + Send + 'static>);
}

/// Runtime services available to extensions.
///
/// `Host` combines the focused domain traits ([`ChannelHost`], [`KvHost`],
/// [`SecretHost`], [`ExecutorHost`]) with runtime identity/device handles.
/// The runtime never decodes extension channel payloads and knows nothing about
/// specific extension protocols. Iroh-native extensions obtain the
/// transport-bound [`crate::IrohTransportHost`] capability through
/// `iroh_transport` when the `iroh` feature is enabled.
pub trait Host: ChannelHost + KvHost + SecretHost + ExecutorHost + Send + Sync + Debug {
    /// Returns the embedding application identifier from [`crate::AppConfig`].
    fn app_id(&self) -> String;

    /// Returns the stable local endpoint identifier.
    fn endpoint_id(&self) -> String;

    /// Returns user-visible information about this device.
    fn device_info(&self) -> DeviceInfo;

    /// Returns the shared paired-device manager.
    fn device_manager(&self) -> Arc<dyn DeviceManager>;

    /// Returns the transport-bound Iroh host capability, when this runtime
    /// provides one.
    ///
    /// Only available when the `iroh` feature is enabled; transport-agnostic
    /// embedders and extensions can compile and implement [`Host`] without
    /// linking Iroh. The default implementation returns `None`.
    #[cfg(feature = "iroh")]
    fn iroh_transport(&self) -> Option<Arc<dyn crate::IrohTransportHost>> {
        None
    }
}
