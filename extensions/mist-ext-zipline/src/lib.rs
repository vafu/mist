#![allow(clippy::missing_errors_doc)]
//! Generic opaque payload channel for Mist Zipline.
//!
//! Mist carries the payload as opaque bytes and never decodes plugin or Sich
//! domain messages. This extension only provides a typed, streamed view of one
//! raw Mist channel for host applications.

use std::fmt::Debug;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use mist_sdk::{ChannelError, ChannelHandler, Extension, ExtensionDescriptor, Host, HostError};
use thiserror::Error;
use tokio::sync::{Mutex as AsyncMutex, broadcast};

const CHANNEL: &str = "zipline";
const MAX_PAYLOAD_BYTES: usize = 8 * 1024 * 1024;
const EVENT_BUFFER: usize = 64;

/// One opaque frame received from a paired peer.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ZiplineFrame {
    pub source_endpoint_id: String,
    pub payload: Vec<u8>,
}

/// Failure while sending or receiving opaque Zipline frames.
#[cfg_attr(feature = "ffi", derive(uniffi::Error))]
#[derive(Debug, Error)]
pub enum ZiplineError {
    #[error("opaque payload is empty")]
    Empty,
    #[error("opaque payload exceeds {MAX_PAYLOAD_BYTES} bytes")]
    TooLarge,
    #[error("invalid endpoint ID: {reason}")]
    InvalidEndpointId { reason: String },
    #[error("unknown paired device {endpoint_id}")]
    UnknownDevice { endpoint_id: String },
    #[error("device {endpoint_id} is disconnected")]
    Disconnected { endpoint_id: String },
    #[error("zipline transport failed: {reason}")]
    Transport { reason: String },
    #[error("the Mist zipline stream is closed")]
    Closed,
    #[error("zipline subscriber missed {count} events")]
    Lagged { count: u64 },
    #[error("zipline executor failed: {reason}")]
    Executor { reason: String },
}

/// Event stream of opaque frames received from paired peers.
#[async_trait]
pub trait ZiplineEventStream: Send + Sync + Debug {
    async fn next(&self) -> Result<ZiplineFrame, ZiplineError>;
}

/// Sends opaque payloads and creates receive streams.
#[async_trait]
pub trait ZiplineTransport: Send + Sync + Debug {
    async fn send(&self, endpoint_id: String, payload: Vec<u8>) -> Result<(), ZiplineError>;
    fn subscribe(&self) -> Arc<dyn ZiplineEventStream>;
}

/// Mist extension registering the `zipline` raw channel.
#[derive(Debug)]
pub struct ZiplineExtension {
    shared: Arc<Shared>,
    transport: Arc<ZiplineService>,
}

impl ZiplineExtension {
    #[must_use]
    pub fn new() -> Arc<Self> {
        let shared = Arc::new(Shared::new());
        let transport = Arc::new(ZiplineService {
            shared: Arc::clone(&shared),
        });
        Arc::new(Self { shared, transport })
    }

    #[must_use]
    pub fn transport(&self) -> Arc<dyn ZiplineTransport> {
        self.transport.clone()
    }
}

impl Default for ZiplineExtension {
    fn default() -> Self {
        Self {
            shared: Arc::new(Shared::new()),
            transport: Arc::new(ZiplineService {
                shared: Arc::new(Shared::new()),
            }),
        }
    }
}

#[derive(Debug)]
struct Shared {
    host: Mutex<Option<Arc<dyn Host>>>,
    events: broadcast::Sender<ZiplineFrame>,
}

impl Shared {
    fn new() -> Self {
        let (events, _) = broadcast::channel(EVENT_BUFFER);
        Self {
            host: Mutex::new(None),
            events,
        }
    }

    fn host(&self) -> Result<Arc<dyn Host>, ZiplineError> {
        self.host
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| ZiplineError::Transport {
                reason: "zipline extension is not attached".to_owned(),
            })
    }
}

#[derive(Debug)]
struct ZiplineService {
    shared: Arc<Shared>,
}

#[async_trait]
impl ZiplineTransport for ZiplineService {
    async fn send(&self, endpoint_id: String, payload: Vec<u8>) -> Result<(), ZiplineError> {
        if payload.is_empty() {
            return Err(ZiplineError::Empty);
        }
        if payload.len() > MAX_PAYLOAD_BYTES {
            return Err(ZiplineError::TooLarge);
        }
        let host = self.shared.host()?;
        host.send(endpoint_id, CHANNEL.to_owned(), payload, None)
            .await
            .map_err(map_host_error)
    }

    fn subscribe(&self) -> Arc<dyn ZiplineEventStream> {
        Arc::new(ZiplineEventService {
            receiver: AsyncMutex::new(self.shared.events.subscribe()),
        })
    }
}

#[derive(Debug)]
struct ZiplineEventService {
    receiver: AsyncMutex<broadcast::Receiver<ZiplineFrame>>,
}

#[async_trait]
impl ZiplineEventStream for ZiplineEventService {
    async fn next(&self) -> Result<ZiplineFrame, ZiplineError> {
        let mut receiver: tokio::sync::MutexGuard<'_, broadcast::Receiver<ZiplineFrame>> =
            self.receiver.lock().await;
        let frame = receiver.recv().await.map_err(|error| match error {
            broadcast::error::RecvError::Closed => ZiplineError::Closed,
            broadcast::error::RecvError::Lagged(count) => ZiplineError::Lagged { count },
        })?;
        Ok(frame)
    }
}

fn map_host_error(error: HostError) -> ZiplineError {
    match error {
        HostError::InvalidEndpointId { reason } => ZiplineError::InvalidEndpointId { reason },
        HostError::UnknownDevice { endpoint_id } => ZiplineError::UnknownDevice { endpoint_id },
        HostError::Closed => ZiplineError::Closed,
        other => ZiplineError::Transport {
            reason: other.to_string(),
        },
    }
}

#[derive(Debug)]
struct ZiplineHandler {
    shared: Arc<Shared>,
}

#[async_trait]
impl ChannelHandler for ZiplineHandler {
    async fn handle_frame(&self, source: String, payload: Vec<u8>) -> Result<(), ChannelError> {
        if payload.is_empty() {
            return Err(ChannelError::invalid_request("opaque payload is empty"));
        }
        if payload.len() > MAX_PAYLOAD_BYTES {
            return Err(ChannelError::new(
                mist_sdk::ChannelErrorCode::TooLarge,
                "opaque payload is too large",
            ));
        }
        let _ = self.shared.events.send(ZiplineFrame {
            source_endpoint_id: source,
            payload,
        });
        Ok(())
    }

    async fn handle_request(
        &self,
        _source: String,
        _payload: Vec<u8>,
    ) -> Result<Vec<u8>, ChannelError> {
        Err(ChannelError::unsupported(
            "zipline channel carries one-way opaque frames",
        ))
    }
}

#[async_trait]
impl Extension for ZiplineExtension {
    fn descriptor(&self) -> ExtensionDescriptor {
        ExtensionDescriptor {
            id: "zipline".to_owned(),
            version: "1".to_owned(),
            channels: vec![CHANNEL.to_owned()],
            protocols: Vec::new(),
        }
    }

    async fn attach(&self, host: Arc<dyn Host>) -> Result<(), HostError> {
        *self
            .shared
            .host
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(host.clone());
        host.attach_channel(
            CHANNEL.to_owned(),
            Arc::new(ZiplineHandler {
                shared: Arc::clone(&self.shared),
            }),
        )
    }

    async fn shutdown(&self) -> Result<(), HostError> {
        *self
            .shared
            .host
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        Ok(())
    }
}

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();
