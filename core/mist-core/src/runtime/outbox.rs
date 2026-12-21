//! In-memory outbound scheduling for extension channels.
//!
//! Sends are never discarded because a peer is temporarily unreachable: they are
//! queued per endpoint and flushed when a connection is installed. The queue is
//! process-local and intentionally not persisted.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, PoisonError};

use iroh::{Endpoint, EndpointId};
use mist_sdk::channel_alpn;

use crate::protocol::write_channel_frame;

/// One scheduled outbound channel frame.
#[derive(Clone, Debug)]
pub(crate) struct Outbound {
    pub(crate) channel: String,
    pub(crate) payload: Vec<u8>,
    pub(crate) tag: Option<String>,
}

/// Per-endpoint FIFO of messages awaiting a connection.
#[derive(Debug, Default)]
pub(crate) struct Outbox {
    pending: Mutex<HashMap<EndpointId, VecDeque<Outbound>>>,
    flushing: Mutex<HashSet<EndpointId>>,
}

impl Outbox {
    pub(crate) fn push(&self, endpoint_id: EndpointId, message: Outbound) {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(endpoint_id)
            .or_default()
            .push_back(message);
    }

    pub(crate) fn push_front(&self, endpoint_id: EndpointId, message: Outbound) {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(endpoint_id)
            .or_default()
            .push_front(message);
    }

    pub(crate) fn pop(&self, endpoint_id: EndpointId) -> Option<Outbound> {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        let queue = pending.get_mut(&endpoint_id)?;
        let message = queue.pop_front();
        if queue.is_empty() {
            pending.remove(&endpoint_id);
        }
        message
    }

    /// Drops queued frames for one endpoint matching `channel` and `tag`.
    ///
    /// Returns how many pending messages were removed.
    pub(crate) fn cancel(&self, endpoint_id: EndpointId, channel: &str, tag: &str) -> usize {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(queue) = pending.get_mut(&endpoint_id) else {
            return 0;
        };
        let before = queue.len();
        queue
            .retain(|message| !(message.channel == channel && message.tag.as_deref() == Some(tag)));
        let removed = before - queue.len();
        if queue.is_empty() {
            pending.remove(&endpoint_id);
        }
        removed
    }

    /// Claims the flush slot for an endpoint.
    ///
    /// Returns `false` when another flush is already draining the queue, which
    /// keeps ordering intact without blocking.
    pub(crate) fn begin_flush(&self, endpoint_id: EndpointId) -> bool {
        self.flushing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(endpoint_id)
    }

    pub(crate) fn end_flush(&self, endpoint_id: EndpointId) {
        self.flushing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&endpoint_id);
    }
}

/// Writes one outbound channel frame on a fresh connection negotiated for the
/// message's channel ALPN.
pub(crate) async fn send(
    endpoint: &Endpoint,
    endpoint_id: EndpointId,
    message: &Outbound,
) -> Result<(), String> {
    let connection = endpoint
        .connect(endpoint_id, channel_alpn(&message.channel).as_slice())
        .await
        .map_err(|error| error.to_string())?;
    let mut stream = connection
        .open_uni()
        .await
        .map_err(|error| error.to_string())?;
    write_channel_frame(&mut stream, &message.payload)
        .await
        .map_err(|error| error.to_string())?;
    stream.finish().map_err(|error| error.to_string())?;
    connection.close(0u32.into(), b"frame sent");
    Ok(())
}
