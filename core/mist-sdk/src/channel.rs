use std::fmt::Debug;

use async_trait::async_trait;

/// Prefix of the ALPN negotiated by every Mist extension channel.
///
/// The full ALPN is `mist/ch/1/<name>` where `<name>` is the channel name.
pub const CHANNEL_ALPN_PREFIX: &str = "mist/ch/1/";

/// Returns the ALPN configured for `name`.
#[must_use]
pub fn channel_alpn(name: &str) -> Vec<u8> {
    format!("{CHANNEL_ALPN_PREFIX}{name}").into_bytes()
}

/// Handler for one extension channel.
///
/// Payloads are opaque length-delimited byte frames. The runtime never decodes
/// them; the extension owns the payload format. `source` is the authenticated
/// endpoint identifier of the paired device that opened the stream.
#[async_trait]
pub trait ChannelHandler: Send + Sync + Debug {
    /// Handles a one-way frame sent by `source`.
    ///
    /// # Errors
    ///
    /// Returns a description of why the frame could not be handled.
    async fn handle_frame(&self, source: String, payload: Vec<u8>) -> Result<(), String>;

    /// Handles a request frame sent by `source` and returns the response payload.
    ///
    /// # Errors
    ///
    /// Returns a description of why the request could not be handled.
    async fn handle_request(&self, source: String, payload: Vec<u8>) -> Result<Vec<u8>, String> {
        let _ = (source, payload);
        Err("channel does not support requests".to_owned())
    }
}
