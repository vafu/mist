//! Shared native runtime for Mist.
//!
//! This crate owns the Iroh endpoint, pairing, authenticated channels,
//! persistence, and the extension [`Host`](mist_sdk::Host) implementation.
//! Feature protocols live in extension crates that talk to the runtime only
//! through `mist-sdk`.

mod channel;
mod device;
mod pairing;
mod protocol;
mod runtime;
mod secrets;
mod storage;

pub mod host;

/// Iroh application protocol negotiated by every Mist connection.
pub(crate) const MIST_ALPN: &[u8] = b"mist/1";
