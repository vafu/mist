use std::fmt::Debug;
use std::sync::Arc;

use async_trait::async_trait;
use thiserror::Error;

/// A built-in Mist feature that can be advertised, enabled, and disabled per
/// peer and direction.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, uniffi::Enum)]
pub enum Capability {
    Notifications,
    Clipboard,
    Media,
    Files,
}

impl Capability {
    /// Stable protocol identifier used by peers and persisted settings.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Notifications => "notifications",
            Self::Clipboard => "clipboard",
            Self::Media => "media",
            Self::Files => "files",
        }
    }
}

/// The direction of a capability preference from the local device's point of
/// view.
///
/// `Outbound` controls content this device sends to a peer. `Inbound` controls
/// content this device accepts from that peer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum CapabilityDirection {
    Outbound,
    Inbound,
}

/// A user-controlled capability preference for one peer and direction.
#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum CapabilityState {
    Enabled,
    Disabled,
}

impl CapabilityState {
    /// Returns whether content is allowed in this direction.
    #[must_use]
    pub fn is_enabled(self) -> bool {
        self == Self::Enabled
    }
}

/// Resolved capability matrix for one trusted peer.
///
/// `outbound` is what this device allows itself to send to the peer. `inbound`
/// is what this device allows itself to receive from the peer. The peer's
/// advertised matrix is retained separately so apps can explain why a send is
/// blocked.
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct PeerCapabilities {
    pub endpoint_id: String,
    pub outbound: Vec<CapabilityPreference>,
    pub inbound: Vec<CapabilityPreference>,
    pub peer_outbound: Vec<CapabilityPreference>,
    pub peer_inbound: Vec<CapabilityPreference>,
}

/// One directional preference entry for a capability.
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct CapabilityPreference {
    pub capability: Capability,
    pub state: CapabilityState,
}

/// Global local enablement for a capability.
///
/// Disabling a capability here makes it unavailable for all peers and is
/// advertised to peers as `Disabled`.
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct LocalCapability {
    pub capability: Capability,
    pub supported: bool,
    pub enabled: bool,
}

/// Failure while reading or changing capability preferences.
#[derive(Debug, Error, uniffi::Error)]
pub enum CapabilityError {
    #[error("invalid endpoint ID: {reason}")]
    InvalidEndpointId { reason: String },
    #[error("unknown paired device {endpoint_id}")]
    UnknownDevice { endpoint_id: String },
    #[error("capability {capability} is disabled globally")]
    FeatureDisabled { capability: String },
    #[error("device {endpoint_id} does not accept {capability} content")]
    IneligibleTarget {
        endpoint_id: String,
        capability: String,
    },
    #[error("capability persistence failed: {reason}")]
    Storage { reason: String },
}

/// Per-peer capability and preference management.
#[uniffi::export]
#[async_trait]
pub trait Capabilities: Send + Sync + Debug {
    /// Returns the local support and global enablement state for every built-in
    /// capability.
    fn local(&self) -> Vec<LocalCapability>;

    /// Returns the full capability matrix for one trusted peer.
    ///
    /// # Errors
    ///
    /// Returns an error for a malformed or unknown endpoint identity.
    fn peer(&self, endpoint_id: String) -> Result<PeerCapabilities, CapabilityError>;

    /// Returns capability matrices for every trusted peer.
    fn peers(&self) -> Vec<PeerCapabilities>;

    /// Changes the global enablement state for one capability.
    ///
    /// # Errors
    ///
    /// Returns an error when the capability is unsupported or persistence fails.
    fn set_local(&self, capability: Capability, enabled: bool) -> Result<(), CapabilityError>;

    /// Changes one direction of this device's preference for a peer.
    ///
    /// # Errors
    ///
    /// Returns an error for an unknown peer or when persistence fails.
    fn set_preference(
        &self,
        endpoint_id: String,
        capability: Capability,
        direction: CapabilityDirection,
        state: CapabilityState,
    ) -> Result<(), CapabilityError>;
}

/// Convenience accessor for the feature service used by app contracts.
pub type SharedCapabilities = Arc<dyn Capabilities>;
