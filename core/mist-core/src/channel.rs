//! Extension channel registry and inbound channel connections.
//!
//! Each channel is negotiated on its own ALPN (`mist/ch/2/<name>`). Payloads
//! are opaque length-delimited frames; the core runtime never decodes them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use iroh::endpoint::Connection;
use mist_sdk::{
    CHANNEL_ALPN_PREFIX, ChannelHandler, ChannelResponse, HostError, channel_alpn,
    encode_channel_response,
};

use crate::protocol::{read_channel_frame, write_channel_frame};
use crate::runtime::Session;

/// Handlers registered by attached extensions.
#[derive(Debug, Default)]
pub(crate) struct ChannelRegistry {
    handlers: Mutex<HashMap<String, Arc<dyn ChannelHandler>>>,
}

impl ChannelRegistry {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Registers `handler` for `name` and returns the ALPN that must be
    /// accepted by the endpoint.
    pub(crate) fn register(
        &self,
        name: &str,
        handler: Arc<dyn ChannelHandler>,
    ) -> Result<Vec<u8>, HostError> {
        if name.is_empty()
            || name.len() > 128
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        {
            return Err(HostError::Other(format!(
                "invalid channel name {name:?}: use 1-128 ASCII letters, digits, '-' or '_'"
            )));
        }
        let mut handlers = self.handlers.lock().unwrap_or_else(PoisonError::into_inner);
        if handlers.contains_key(name) {
            return Err(HostError::Other(format!(
                "channel {name:?} is already registered"
            )));
        }
        handlers.insert(name.to_owned(), handler);
        Ok(channel_alpn(name))
    }

    pub(crate) fn handler(&self, alpn: &[u8]) -> Option<Arc<dyn ChannelHandler>> {
        let name = std::str::from_utf8(alpn)
            .ok()?
            .strip_prefix(CHANNEL_ALPN_PREFIX)?;
        self.handlers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(name)
            .cloned()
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
    loop {
        tokio::select! {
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
                let response = match handler.handle_request(source_id.clone(), payload).await {
                    Ok(bytes) => ChannelResponse::Ok(bytes),
                    Err(error) => ChannelResponse::Err(error),
                };
                let _ = write_channel_frame(&mut send, &encode_channel_response(&response)).await;
                let _ = send.finish();
                let _ = send.stopped().await;
            }
            _ = connection.closed() => break,
        }
    }
}
