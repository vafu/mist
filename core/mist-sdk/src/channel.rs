use std::fmt::Debug;

use async_trait::async_trait;
use thiserror::Error;

/// Prefix of the ALPN negotiated by every Mist extension channel.
///
/// The full ALPN is `mist/ch/2/<name>` where `<name>` is the channel name.
/// Version 2 carries the explicit [`ChannelResponse`] envelope on request
/// streams; one-way frames remain opaque payloads.
pub const CHANNEL_ALPN_PREFIX: &str = "mist/ch/2/";

/// Reserved session ALPN (`mist/1`).
pub const SESSION_ALPN: &[u8] = b"mist/1";

/// Maximum size of one channel frame including its response envelope.
pub const MAX_CHANNEL_FRAME_SIZE: usize = 16 * 1024 * 1024;

/// Maximum UTF-8 bytes carried in a channel error message.
pub const MAX_CHANNEL_ERROR_MESSAGE_BYTES: usize = 4096;

/// Wire version of the channel response envelope.
pub const CHANNEL_ENVELOPE_VERSION: u8 = 1;

/// Validates a channel name (`1..=128` ASCII alphanumerics, `-`, or `_`).
///
/// # Errors
///
/// Returns a human-readable reason when the name violates the channel naming
/// rules.
pub fn validate_channel_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 128
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(format!(
            "invalid channel name {name:?}: use 1-128 ASCII letters, digits, '-' or '_'"
        ));
    }
    Ok(())
}

/// Returns the ALPN configured for `name`.
#[must_use]
pub fn channel_alpn(name: &str) -> Vec<u8> {
    format!("{CHANNEL_ALPN_PREFIX}{name}").into_bytes()
}

/// Machine-readable category for a channel request failure.
#[non_exhaustive]
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChannelErrorCode {
    InvalidRequest = 1,
    Unsupported = 2,
    NotFound = 3,
    Rejected = 4,
    Internal = 5,
    TooLarge = 6,
}

impl ChannelErrorCode {
    fn from_u8(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::InvalidRequest),
            2 => Some(Self::Unsupported),
            3 => Some(Self::NotFound),
            4 => Some(Self::Rejected),
            5 => Some(Self::Internal),
            6 => Some(Self::TooLarge),
            _ => None,
        }
    }
}

/// Error returned by a channel handler for a frame or request.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
#[error("{message}")]
pub struct ChannelError {
    /// Error category.
    pub code: ChannelErrorCode,
    /// Human-readable error message.
    pub message: String,
}

impl ChannelError {
    /// Creates a channel error with `code` and `message`.
    #[must_use]
    pub fn new(code: ChannelErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// Invalid request payload or semantics.
    #[must_use]
    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(ChannelErrorCode::InvalidRequest, message)
    }

    /// Channel operation is not supported.
    #[must_use]
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(ChannelErrorCode::Unsupported, message)
    }
}

impl From<String> for ChannelError {
    fn from(message: String) -> Self {
        Self::invalid_request(message)
    }
}

impl From<&str> for ChannelError {
    fn from(message: &str) -> Self {
        Self::invalid_request(message)
    }
}

/// Response envelope carried by a channel request/response stream.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ChannelResponse {
    /// Handler accepted the request and produced `payload`.
    Ok(Vec<u8>),
    /// Handler rejected or failed the request.
    Err(ChannelError),
}

/// Encodes a [`ChannelResponse`] for a bidirectional channel stream.
#[must_use]
pub fn encode_channel_response(response: &ChannelResponse) -> Vec<u8> {
    match response {
        ChannelResponse::Ok(payload) => {
            let mut bytes = Vec::with_capacity(2 + payload.len());
            bytes.push(CHANNEL_ENVELOPE_VERSION);
            bytes.push(0);
            bytes.extend_from_slice(payload);
            bytes
        }
        ChannelResponse::Err(error) => {
            let message = truncate_utf8(&error.message, MAX_CHANNEL_ERROR_MESSAGE_BYTES);
            let mut bytes = Vec::with_capacity(3 + message.len());
            bytes.push(CHANNEL_ENVELOPE_VERSION);
            bytes.push(1);
            bytes.push(error.code as u8);
            bytes.extend_from_slice(message.as_bytes());
            bytes
        }
    }
}

/// Decodes a [`ChannelResponse`] from a bidirectional channel stream.
///
/// # Errors
///
/// Returns an invalid-request error when the envelope is truncated or has an
/// unknown status/error code, and an unsupported error for unknown versions.
pub fn decode_channel_response(bytes: &[u8]) -> Result<ChannelResponse, ChannelError> {
    let Some(version) = bytes.first() else {
        return Err(ChannelError::invalid_request("channel response is empty"));
    };
    if *version != CHANNEL_ENVELOPE_VERSION {
        return Err(ChannelError::unsupported(format!(
            "unsupported channel response version {version}"
        )));
    }
    let Some(status) = bytes.get(1) else {
        return Err(ChannelError::invalid_request(
            "channel response is missing status",
        ));
    };
    match *status {
        0 => Ok(ChannelResponse::Ok(bytes[2..].to_vec())),
        1 => {
            let Some(code_byte) = bytes.get(2) else {
                return Err(ChannelError::invalid_request(
                    "channel error response is missing code",
                ));
            };
            let Some(code) = ChannelErrorCode::from_u8(*code_byte) else {
                return Err(ChannelError::invalid_request(format!(
                    "unknown channel error code {code_byte}"
                )));
            };
            let message = std::str::from_utf8(&bytes[3..])
                .map_err(|_| ChannelError::invalid_request("channel error message is not UTF-8"))?
                .to_owned();
            Ok(ChannelResponse::Err(ChannelError { code, message }))
        }
        other => Err(ChannelError::invalid_request(format!(
            "unknown channel response status {other}"
        ))),
    }
}

fn truncate_utf8(value: &str, max_bytes: usize) -> &str {
    if value.len() <= max_bytes {
        return value;
    }
    let mut end = max_bytes;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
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
    /// Returns a [`ChannelError`] describing why the frame could not be
    /// handled.
    async fn handle_frame(&self, source: String, payload: Vec<u8>) -> Result<(), ChannelError>;

    /// Handles a request frame sent by `source` and returns the response payload.
    ///
    /// # Errors
    ///
    /// Returns a [`ChannelError`] describing why the request could not be
    /// handled.
    async fn handle_request(
        &self,
        source: String,
        payload: Vec<u8>,
    ) -> Result<Vec<u8>, ChannelError> {
        let _ = (source, payload);
        Err(ChannelError::unsupported(
            "channel does not support requests",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_alpn_uses_envelope_version() {
        assert_eq!(channel_alpn("files"), b"mist/ch/2/files");
    }

    #[test]
    fn response_envelope_round_trips_ok_and_err() {
        let ok = ChannelResponse::Ok(b"payload".to_vec());
        let encoded = encode_channel_response(&ok);
        assert_eq!(decode_channel_response(&encoded).unwrap(), ok);

        let err =
            ChannelResponse::Err(ChannelError::new(ChannelErrorCode::Rejected, "not allowed"));
        let encoded = encode_channel_response(&err);
        assert_eq!(decode_channel_response(&encoded).unwrap(), err);
    }

    #[test]
    fn invalid_envelopes_are_rejected() {
        assert!(decode_channel_response(&[]).is_err());
        assert!(decode_channel_response(&[2, 0]).is_err());
        assert!(decode_channel_response(&[1]).is_err());
        assert!(decode_channel_response(&[1, 9]).is_err());
        assert!(decode_channel_response(&[1, 1]).is_err());
        assert!(decode_channel_response(&[1, 1, 99]).is_err());
        assert!(decode_channel_response(&[1, 1, 1, 0xff]).is_err());
    }

    #[test]
    fn overlong_error_messages_are_truncated_on_a_char_boundary() {
        let message = "x".repeat(MAX_CHANNEL_ERROR_MESSAGE_BYTES + 10);
        let encoded = encode_channel_response(&ChannelResponse::Err(ChannelError::new(
            ChannelErrorCode::Internal,
            message,
        )));
        assert!(encoded.len() <= 3 + MAX_CHANNEL_ERROR_MESSAGE_BYTES);
        let decoded = decode_channel_response(&encoded).unwrap();
        match decoded {
            ChannelResponse::Err(error) => {
                assert_eq!(error.code, ChannelErrorCode::Internal);
                assert_eq!(error.message.len(), MAX_CHANNEL_ERROR_MESSAGE_BYTES);
            }
            ChannelResponse::Ok(_) => panic!("expected error response"),
        }
    }
}
