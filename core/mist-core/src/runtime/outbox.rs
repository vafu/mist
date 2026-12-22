//! In-memory outbound scheduling for extension channels.
//!
//! Sends are never discarded because a peer is temporarily unreachable: they are
//! queued per endpoint and flushed when a connection is installed or a new
//! frame is queued. Queues are bounded per endpoint (messages and bytes) and
//! process-local; they are intentionally not persisted.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use iroh::{Endpoint, EndpointId};
use mist_sdk::channel_alpn;

use crate::protocol::write_channel_frame;

const OUTBOX_STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// One scheduled outbound channel frame.
#[derive(Clone, Debug)]
pub(crate) struct Outbound {
    pub(crate) channel: String,
    pub(crate) payload: Vec<u8>,
    pub(crate) tag: Option<String>,
}

impl Outbound {
    fn accounted_bytes(&self) -> usize {
        self.payload.len() + self.channel.len() + self.tag.as_ref().map_or(0, String::len)
    }
}

/// Per-endpoint queue bounds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct OutboxLimits {
    pub(crate) max_messages_per_endpoint: usize,
    pub(crate) max_bytes_per_endpoint: usize,
}

impl Default for OutboxLimits {
    fn default() -> Self {
        Self {
            max_messages_per_endpoint: 256,
            max_bytes_per_endpoint: 8 * 1024 * 1024,
        }
    }
}

/// Failure while queuing an outbound frame.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum OutboxError {
    Full { reason: String },
}

#[derive(Debug, Default)]
struct EndpointQueue {
    messages: VecDeque<Outbound>,
    bytes: usize,
    flushing: bool,
    in_flight: usize,
    reschedule: bool,
}

impl EndpointQueue {
    fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }
}

/// Per-endpoint FIFO of messages awaiting a connection.
#[derive(Debug)]
pub(crate) struct Outbox {
    queues: Mutex<HashMap<EndpointId, EndpointQueue>>,
    limits: OutboxLimits,
}

impl Default for Outbox {
    fn default() -> Self {
        Self::new(OutboxLimits::default())
    }
}

impl Outbox {
    pub(crate) fn new(limits: OutboxLimits) -> Self {
        Self {
            queues: Mutex::new(HashMap::new()),
            limits,
        }
    }

    /// Enqueues `message`, enforcing per-endpoint message and byte bounds.
    pub(crate) fn push(
        &self,
        endpoint_id: EndpointId,
        message: Outbound,
    ) -> Result<(), OutboxError> {
        let size = message.accounted_bytes();
        let mut queues = self.queues.lock().unwrap_or_else(PoisonError::into_inner);
        let queue = queues.entry(endpoint_id).or_default();
        if queue.messages.len() + queue.in_flight >= self.limits.max_messages_per_endpoint {
            return Err(OutboxError::Full {
                reason: format!(
                    "queue already holds {} messages",
                    self.limits.max_messages_per_endpoint
                ),
            });
        }
        if queue.bytes.saturating_add(size) > self.limits.max_bytes_per_endpoint {
            return Err(OutboxError::Full {
                reason: format!(
                    "queue would exceed {} bytes",
                    self.limits.max_bytes_per_endpoint
                ),
            });
        }
        queue.bytes += size;
        queue.messages.push_back(message);
        if queue.flushing {
            queue.reschedule = true;
        }
        Ok(())
    }

    /// Returns the next queued message, or releases the flush slot when empty.
    ///
    /// The flushing flag and queue are guarded by the same mutex as [`push`],
    /// so a message enqueued concurrently is never stranded between the last
    /// pop and the end of a flush.
    pub(crate) fn next(&self, endpoint_id: EndpointId) -> Option<Outbound> {
        let mut queues = self.queues.lock().unwrap_or_else(PoisonError::into_inner);
        let queue = queues.get_mut(&endpoint_id)?;
        if let Some(message) = queue.messages.pop_front() {
            // Bytes stay accounted until `complete`/`requeue_front` so an
            // in-flight message still counts toward the endpoint bound.
            queue.in_flight += 1;
            return Some(message);
        }
        if queue.is_empty() {
            queues.remove(&endpoint_id);
        } else {
            queue.flushing = false;
        }
        None
    }

    /// Marks the popped message as sent and releases its byte budget.
    pub(crate) fn complete(&self, endpoint_id: EndpointId, message: &Outbound) {
        let mut queues = self.queues.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(queue) = queues.get_mut(&endpoint_id) {
            queue.bytes = queue.bytes.saturating_sub(message.accounted_bytes());
            queue.in_flight = queue.in_flight.saturating_sub(1);
        }
    }

    /// Requeues a failed message at the front and releases the flush slot.
    ///
    /// The next flush is triggered reactively by a connection install or a new
    /// queued frame (Mist avoids timer-driven retry loops).
    pub(crate) fn requeue_front(&self, endpoint_id: EndpointId, message: Outbound) -> bool {
        let size = message.accounted_bytes();
        let mut queues = self.queues.lock().unwrap_or_else(PoisonError::into_inner);
        let queue = queues.entry(endpoint_id).or_default();
        if queue.messages.is_empty() && queue.bytes == 0 {
            queue.bytes = size;
        }
        queue.messages.push_front(message);
        queue.in_flight = queue.in_flight.saturating_sub(1);
        queue.flushing = false;
        let reschedule = queue.reschedule;
        queue.reschedule = false;
        reschedule
    }

    /// Drops queued frames for one endpoint matching `channel` and `tag`.
    ///
    /// Returns how many pending messages were removed.
    pub(crate) fn cancel(&self, endpoint_id: EndpointId, channel: &str, tag: &str) -> usize {
        let mut queues = self.queues.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(queue) = queues.get_mut(&endpoint_id) else {
            return 0;
        };
        let before = queue.messages.len();
        let mut removed_bytes = 0;
        queue.messages.retain(|message| {
            let matches = message.channel == channel && message.tag.as_deref() == Some(tag);
            if matches {
                removed_bytes += message.accounted_bytes();
            }
            !matches
        });
        queue.bytes = queue.bytes.saturating_sub(removed_bytes);
        let removed = before - queue.messages.len();
        if queue.messages.is_empty() && !queue.flushing {
            queues.remove(&endpoint_id);
        }
        removed
    }

    /// Claims the flush slot for an endpoint when queued work exists.
    pub(crate) fn begin_flush(&self, endpoint_id: EndpointId) -> bool {
        let mut queues = self.queues.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(queue) = queues.get_mut(&endpoint_id) else {
            return false;
        };
        if queue.flushing || queue.messages.is_empty() {
            return false;
        }
        queue.flushing = true;
        true
    }

    #[cfg(test)]
    fn len(&self, endpoint_id: EndpointId) -> usize {
        self.queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&endpoint_id)
            .map_or(0, |queue| queue.messages.len())
    }
}

/// Failure while sending one outbound channel frame.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum OutboxSendError {
    Retryable { reason: String },
    Permanent { reason: String },
}

fn retryable(reason: impl std::fmt::Display) -> OutboxSendError {
    OutboxSendError::Retryable {
        reason: reason.to_string(),
    }
}

fn classify_connect_message(message: String) -> OutboxSendError {
    let lower = message.to_lowercase();
    if lower.contains("alpn")
        || lower.contains("no common protocol")
        || lower.contains("protocol mismatch")
        || lower.contains("doesn't support any known protocol")
        || lower.contains("does not support any known protocol")
        || lower.contains("no application protocol")
        || lower.contains("no_application_protocol")
    {
        OutboxSendError::Permanent { reason: message }
    } else {
        OutboxSendError::Retryable { reason: message }
    }
}

/// Writes one outbound channel frame on a fresh connection negotiated for the
/// message's channel ALPN.
pub(crate) async fn send(
    endpoint: &Endpoint,
    endpoint_id: EndpointId,
    message: &Outbound,
) -> Result<(), OutboxSendError> {
    let connection = endpoint
        .connect(endpoint_id, channel_alpn(&message.channel).as_slice())
        .await
        .map_err(|error| classify_connect_message(error.to_string()))?;
    let mut stream = connection.open_uni().await.map_err(retryable)?;
    write_channel_frame(&mut stream, &message.payload)
        .await
        .map_err(retryable)?;
    stream.finish().map_err(retryable)?;
    match tokio::time::timeout(OUTBOX_STOP_TIMEOUT, stream.stopped()).await {
        Ok(Ok(_)) => {
            connection.close(0u32.into(), b"frame sent");
            Ok(())
        }
        Ok(Err(error)) => {
            connection.close(0u32.into(), b"frame send failed");
            Err(retryable(error))
        }
        Err(_) => {
            connection.close(0u32.into(), b"frame send timed out");
            Err(OutboxSendError::Retryable {
                reason: "timed out waiting for stream acknowledgement".to_owned(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint_id() -> EndpointId {
        iroh::SecretKey::generate().public()
    }

    fn message(channel: &str, payload: &[u8], tag: Option<&str>) -> Outbound {
        Outbound {
            channel: channel.to_owned(),
            payload: payload.to_vec(),
            tag: tag.map(ToOwned::to_owned),
        }
    }

    #[test]
    fn preserves_fifo_order_and_accounts_bytes() {
        let outbox = Outbox::default();
        let peer = endpoint_id();
        outbox.push(peer, message("files", b"one", None)).unwrap();
        outbox.push(peer, message("files", b"two", None)).unwrap();
        assert!(outbox.begin_flush(peer));
        let popped = outbox.next(peer).unwrap();
        assert_eq!(popped.payload, b"one");
        // In-flight message still counts toward the byte budget.
        assert_eq!(outbox.len(peer), 1);
        outbox.complete(peer, &popped);
        let popped = outbox.next(peer).unwrap();
        assert_eq!(popped.payload, b"two");
        outbox.complete(peer, &popped);
        assert!(outbox.next(peer).is_none());
        assert!(!outbox.begin_flush(peer));
        assert_eq!(outbox.len(peer), 0);
    }

    #[test]
    fn enforces_message_and_byte_bounds() {
        let peer = endpoint_id();
        let outbox = Outbox::new(OutboxLimits {
            max_messages_per_endpoint: 2,
            max_bytes_per_endpoint: 1024,
        });
        outbox.push(peer, message("files", b"a", None)).unwrap();
        outbox.push(peer, message("files", b"b", None)).unwrap();
        assert!(matches!(
            outbox.push(peer, message("files", b"c", None)),
            Err(OutboxError::Full { .. })
        ));

        let outbox = Outbox::new(OutboxLimits {
            max_messages_per_endpoint: 10,
            max_bytes_per_endpoint: 7,
        });
        assert!(matches!(
            outbox.push(peer, message("files", b"too-big", None)),
            Err(OutboxError::Full { .. })
        ));
        outbox.push(peer, message("f", b"123", None)).unwrap();
        assert!(matches!(
            outbox.push(peer, message("f", b"456", None)),
            Err(OutboxError::Full { .. })
        ));
        assert!(outbox.begin_flush(peer));
        let popped = outbox.next(peer).unwrap();
        outbox.complete(peer, &popped);
        outbox.push(peer, message("f", b"456", None)).unwrap();
        assert!(outbox.next(peer).is_some());
        assert!(outbox.next(peer).is_none());
    }

    #[test]
    fn cancel_removes_matching_tagged_messages_and_frees_bytes() {
        let peer = endpoint_id();
        let outbox = Outbox::new(OutboxLimits {
            max_messages_per_endpoint: 2,
            max_bytes_per_endpoint: 1024,
        });
        outbox
            .push(peer, message("notifications", b"1", Some("same")))
            .unwrap();
        outbox
            .push(peer, message("notifications", b"2", Some("other")))
            .unwrap();
        assert_eq!(outbox.cancel(peer, "notifications", "same"), 1);
        assert_eq!(outbox.len(peer), 1);
        outbox
            .push(peer, message("notifications", b"3", Some("new")))
            .unwrap();
        assert!(outbox.begin_flush(peer));
        let popped = outbox.next(peer).unwrap();
        assert_eq!(popped.payload, b"2");
        let popped = outbox.next(peer).unwrap();
        assert_eq!(popped.payload, b"3");
        assert!(outbox.next(peer).is_none());
    }

    #[test]
    fn failed_send_requeues_front_and_preserves_order() {
        let peer = endpoint_id();
        let outbox = Outbox::default();
        let first = message("files", b"first", None);
        outbox.push(peer, first.clone()).unwrap();
        assert!(outbox.begin_flush(peer));
        let popped = outbox.next(peer).unwrap();
        assert!(!outbox.requeue_front(peer, popped));
        // Flush slot released; new work can schedule again.
        assert!(outbox.begin_flush(peer));
        outbox
            .push(peer, message("files", b"second", None))
            .unwrap();
        let popped = outbox.next(peer).unwrap();
        assert_eq!(popped.payload, b"first");
        outbox.complete(peer, &popped);
        let popped = outbox.next(peer).unwrap();
        assert_eq!(popped.payload, b"second");
        outbox.complete(peer, &popped);
        assert!(outbox.next(peer).is_none());
    }

    #[test]
    fn connect_errors_are_classified_for_retry() {
        assert!(matches!(
            classify_connect_message("peer closed: no common protocol".to_owned()),
            OutboxSendError::Permanent { .. }
        ));
        assert!(matches!(
            classify_connect_message("peer doesn't support any known protocol".to_owned()),
            OutboxSendError::Permanent { .. }
        ));
        assert!(matches!(
            classify_connect_message("relay unavailable".to_owned()),
            OutboxSendError::Retryable { .. }
        ));
    }

    #[test]
    fn push_during_failed_flush_requests_reschedule() {
        let peer = endpoint_id();
        let outbox = Outbox::default();
        outbox.push(peer, message("files", b"first", None)).unwrap();
        assert!(outbox.begin_flush(peer));
        let popped = outbox.next(peer).unwrap();
        // A second frame arrives while the first is in flight.
        outbox
            .push(peer, message("files", b"second", None))
            .unwrap();
        assert!(outbox.requeue_front(peer, popped));
        // Reschedule was requested and the queue is flushable again.
        assert!(outbox.begin_flush(peer));
    }

    #[test]
    fn concurrent_push_during_last_pop_is_not_lost() {
        let peer = endpoint_id();
        let outbox = Outbox::default();
        outbox.push(peer, message("files", b"first", None)).unwrap();
        assert!(outbox.begin_flush(peer));
        assert!(outbox.next(peer).is_some());
        // A push while flushing is accepted; subsequent next() sees it even
        // though the flusher already drained everything before it.
        outbox.push(peer, message("files", b"late", None)).unwrap();
        assert!(!outbox.begin_flush(peer), "flusher still owns the slot");
        let popped = outbox.next(peer).unwrap();
        assert_eq!(popped.payload, b"late");
        outbox.complete(peer, &popped);
        assert!(outbox.next(peer).is_none());

        // A push after the flusher releases the slot schedules a new flush.
        outbox.push(peer, message("files", b"after", None)).unwrap();
        assert!(outbox.begin_flush(peer));
        assert!(outbox.next(peer).is_some());
        assert!(outbox.next(peer).is_none());
    }
}
