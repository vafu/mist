//! Extension channel registry and inbound channel connections.
//!
//! Each channel is negotiated on its own ALPN (`mist/ch/2/<name>`). Payloads
//! are opaque length-delimited frames; the core runtime never decodes them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use iroh::endpoint::Connection;
use mist_sdk::{
    CHANNEL_ALPN_PREFIX, ChannelError, ChannelErrorCode, ChannelHandler, ChannelResponse,
    HostError, MAX_CHANNEL_FRAME_SIZE, channel_alpn, encode_channel_response,
    validate_channel_name,
};

use crate::protocol::{read_channel_frame, write_channel_frame};
use crate::runtime::Session;

type OwnedChannelHandler = (String, Arc<dyn ChannelHandler>);

/// Handlers registered by attached extensions.
#[derive(Debug, Default)]
pub(crate) struct ChannelRegistry {
    handlers: Mutex<HashMap<String, OwnedChannelHandler>>,
}

impl ChannelRegistry {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Registers `handler` for `name` and returns the ALPN that must be
    /// accepted by the endpoint.
    pub(crate) fn register(
        &self,
        owner: &str,
        name: &str,
        handler: Arc<dyn ChannelHandler>,
    ) -> Result<Vec<u8>, HostError> {
        validate_channel_name(name).map_err(HostError::Other)?;
        let mut handlers = self.handlers.lock().unwrap_or_else(PoisonError::into_inner);
        if handlers.contains_key(name) {
            return Err(HostError::Other(format!(
                "channel {name:?} is already registered"
            )));
        }
        handlers.insert(name.to_owned(), (owner.to_owned(), handler));
        Ok(channel_alpn(name))
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.handlers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(name)
    }

    pub(crate) fn handler(&self, alpn: &[u8]) -> Option<Arc<dyn ChannelHandler>> {
        let name = std::str::from_utf8(alpn)
            .ok()?
            .strip_prefix(CHANNEL_ALPN_PREFIX)?;
        self.handlers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(name)
            .map(|(_, handler)| Arc::clone(handler))
    }

    pub(crate) fn unregister_owner(&self, owner: &str) -> Vec<String> {
        let mut handlers = self.handlers.lock().unwrap_or_else(PoisonError::into_inner);
        let removed: Vec<String> = handlers
            .iter()
            .filter(|(_, (registered_owner, _))| registered_owner == owner)
            .map(|(name, (_, _))| name.clone())
            .collect();
        for name in &removed {
            handlers.remove(name);
        }
        removed
    }
}

/// Accepts inbound streams on a channel connection.
///
/// Unidirectional streams carry one-way frames; bidirectional streams carry
/// one request and one response. Inbound channel connections require a paired
/// endpoint.
pub(crate) async fn accept_channel_connection(session: Arc<Session>, connection: Connection) {
    let source = connection.remote_id();
    if !session.devices_contains(source) {
        connection.close(2_u32.into(), b"unpaired endpoint");
        return;
    }
    let Some(handler) = session.channels().handler(connection.alpn()) else {
        connection.close(3_u32.into(), b"unknown channel");
        return;
    };
    let source_id = source.to_string();
    let mut closed = session.lifecycle().subscribe_closed();
    loop {
        if !session.lifecycle().is_running() {
            break;
        }
        tokio::select! {
            changed = closed.changed() => {
                if changed.is_err() || *closed.borrow() { break; }
            }
            inbound = connection.accept_uni() => {
                let Ok(mut recv) = inbound else { break };
                let Ok(payload) = read_channel_frame(&mut recv).await else { break };
                if let Err(error) = handler.handle_frame(source_id.clone(), payload).await {
                    eprintln!(
                        "mist-core: channel frame from {source_id} rejected ({:?}): {}",
                        error.code, error.message
                    );
                }
            }
            inbound = connection.accept_bi() => {
                let Ok((mut send, mut recv)) = inbound else { break };
                let Ok(payload) = read_channel_frame(&mut recv).await else { break };
                let mut response = match handler.handle_request(source_id.clone(), payload).await {
                    Ok(bytes) => ChannelResponse::Ok(bytes),
                    Err(error) => ChannelResponse::Err(error),
                };
                let mut encoded = encode_channel_response(&response);
                if encoded.len() > MAX_CHANNEL_FRAME_SIZE {
                    response = ChannelResponse::Err(ChannelError::new(
                        ChannelErrorCode::TooLarge,
                        "channel response exceeds the maximum frame size",
                    ));
                    encoded = encode_channel_response(&response);
                }
                if write_channel_frame(&mut send, &encoded).await.is_err() {
                    connection.close(4_u32.into(), b"response write failed");
                    break;
                }
                if send.finish().is_err() {
                    break;
                }
                if send.stopped().await.is_err() {
                    break;
                }
            }
            _ = connection.closed() => break,
        }
    }
}
