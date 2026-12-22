use std::fmt::Debug;
use std::sync::Arc;

use async_trait::async_trait;

use crate::{Host, HostError, channel_alpn, validate_channel_name};

/// Local metadata describing an extension for composition validation and
/// diagnostics.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ExtensionDescriptor {
    /// Stable extension identifier.
    pub id: String,
    /// Extension/protocol version string.
    pub version: String,
    /// Named channels registered by this extension.
    pub channels: Vec<String>,
    /// Raw transport ALPNs served by this extension.
    pub protocols: Vec<Vec<u8>>,
}

/// Failure while validating an extension descriptor or composition.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("invalid extension descriptor {name}: {reason}")]
pub struct ExtensionDescriptorError {
    pub name: String,
    pub reason: String,
}

impl ExtensionDescriptorError {
    fn new(name: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            reason: reason.into(),
        }
    }
}

/// Validates `descriptor` against reserved names and already registered
/// descriptors.
///
/// # Errors
///
/// Returns [`ExtensionDescriptorError`] when the descriptor has an empty id,
/// invalid/duplicate channels or protocols, reserved ALPNs, or channel/protocol
/// cross-collisions.
pub fn validate_descriptor(
    descriptor: &ExtensionDescriptor,
    existing: &[ExtensionDescriptor],
) -> Result<(), ExtensionDescriptorError> {
    if descriptor.id.trim().is_empty() {
        return Err(ExtensionDescriptorError::new(
            descriptor.id.clone(),
            "extension id must not be empty",
        ));
    }
    if existing.iter().any(|other| other.id == descriptor.id) {
        return Err(ExtensionDescriptorError::new(
            &descriptor.id,
            "duplicate extension id",
        ));
    }
    for (index, channel) in descriptor.channels.iter().enumerate() {
        validate_channel_name(channel)
            .map_err(|reason| ExtensionDescriptorError::new(&descriptor.id, reason))?;
        if descriptor.channels[..index].contains(channel)
            || existing
                .iter()
                .any(|other| other.channels.contains(channel))
        {
            return Err(ExtensionDescriptorError::new(
                &descriptor.id,
                format!("duplicate channel {channel:?}"),
            ));
        }
        let alpn = channel_alpn(channel);
        if descriptor.protocols.contains(&alpn)
            || existing.iter().any(|other| other.protocols.contains(&alpn))
        {
            return Err(ExtensionDescriptorError::new(
                &descriptor.id,
                format!("channel {channel:?} collides with protocol ALPN"),
            ));
        }
    }
    for (index, protocol) in descriptor.protocols.iter().enumerate() {
        if protocol.is_empty() || protocol.len() > 255 {
            return Err(ExtensionDescriptorError::new(
                &descriptor.id,
                "protocol ALPN must contain between 1 and 255 bytes",
            ));
        }
        if protocol.as_slice() == crate::SESSION_ALPN
            || protocol.starts_with(crate::CHANNEL_ALPN_PREFIX.as_bytes())
        {
            return Err(ExtensionDescriptorError::new(
                &descriptor.id,
                format!(
                    "protocol ALPN {:?} uses a reserved namespace",
                    String::from_utf8_lossy(protocol)
                ),
            ));
        }
        if descriptor.protocols[..index].contains(protocol)
            || existing
                .iter()
                .any(|other| other.protocols.contains(protocol))
        {
            return Err(ExtensionDescriptorError::new(
                &descriptor.id,
                format!("duplicate protocol {:?}", String::from_utf8_lossy(protocol)),
            ));
        }
        if descriptor.channels.iter().any(|channel| {
            channel.as_bytes() == protocol.as_slice() || channel_alpn(channel) == *protocol
        }) || existing.iter().any(|other| {
            other.channels.iter().any(|channel| {
                channel.as_bytes() == protocol.as_slice() || channel_alpn(channel) == *protocol
            })
        }) {
            return Err(ExtensionDescriptorError::new(
                &descriptor.id,
                format!(
                    "protocol {:?} collides with a channel name",
                    String::from_utf8_lossy(protocol)
                ),
            ));
        }
    }
    Ok(())
}

/// Validates a complete descriptor list in order.
///
/// # Errors
///
/// Returns the first [`ExtensionDescriptorError`] found.
pub fn validate_descriptors(
    descriptors: &[ExtensionDescriptor],
) -> Result<(), ExtensionDescriptorError> {
    let mut seen: Vec<ExtensionDescriptor> = Vec::with_capacity(descriptors.len());
    for descriptor in descriptors {
        validate_descriptor(descriptor, &seen)?;
        seen.push(descriptor.clone());
    }
    Ok(())
}

/// A Mist extension that attaches to a running runtime.
///
/// Extensions register channel or protocol handlers and keep their own service
/// state. The host application that constructed the extension can obtain the
/// extension's service objects after [`Extension::attach`] returned.
#[async_trait]
pub trait Extension: Send + Sync + Debug {
    /// Returns this extension's local descriptor.
    fn descriptor(&self) -> ExtensionDescriptor;

    /// Returns a stable identifier for this extension. Used for composition
    /// validation, diagnostics, and startup error reporting.
    fn id(&self) -> String {
        self.descriptor().id
    }

    /// Registers handlers and initializes extension state.
    ///
    /// # Errors
    ///
    /// Returns an error when the extension cannot initialize (for example a
    /// required store cannot be opened).
    async fn attach(&self, host: Arc<dyn Host>) -> Result<(), HostError>;

    /// Releases extension resources when the runtime shuts down.
    ///
    /// # Errors
    ///
    /// Returns an error when a resource cannot be released cleanly.
    async fn shutdown(&self) -> Result<(), HostError> {
        Ok(())
    }
}
