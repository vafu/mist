//! Built-in capability support and per-peer directional preferences.

mod registry;
mod service;

#[cfg(test)]
mod test;

pub(crate) use registry::CapabilityRegistry;
pub(crate) use service::IrohCapabilities;

use iroh::EndpointId;

use crate::{Capability, CapabilityDirection, CapabilityPreference, CapabilityState};

/// All built-in capabilities in stable display order.
pub(crate) const ALL_CAPABILITIES: [Capability; 4] = [
    Capability::Notifications,
    Capability::Clipboard,
    Capability::Media,
    Capability::Files,
];

/// Directional policies for one trusted peer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PeerCapabilityPolicy {
    pub(crate) outbound: [CapabilityState; 4],
    pub(crate) inbound: [CapabilityState; 4],
    pub(crate) peer_outbound: [CapabilityState; 4],
    pub(crate) peer_inbound: [CapabilityState; 4],
    pub(crate) peer_advertised: bool,
}

impl PeerCapabilityPolicy {
    pub(crate) fn enabled() -> Self {
        Self {
            outbound: [CapabilityState::Enabled; 4],
            inbound: [CapabilityState::Enabled; 4],
            peer_outbound: [CapabilityState::Enabled; 4],
            peer_inbound: [CapabilityState::Enabled; 4],
            peer_advertised: false,
        }
    }

    pub(crate) fn set_state(
        &mut self,
        capability: Capability,
        direction: CapabilityDirection,
        state: CapabilityState,
    ) {
        let index = capability_index(capability);
        match direction {
            CapabilityDirection::Outbound => self.outbound[index] = state,
            CapabilityDirection::Inbound => self.inbound[index] = state,
        }
    }
}

/// Returns the index of a capability in [`ALL_CAPABILITIES`].
pub(crate) fn capability_index(capability: Capability) -> usize {
    match capability {
        Capability::Notifications => 0,
        Capability::Clipboard => 1,
        Capability::Media => 2,
        Capability::Files => 3,
    }
}

/// Builds a preference list for a capability-state array.
pub(crate) fn preferences(states: [CapabilityState; 4]) -> Vec<CapabilityPreference> {
    ALL_CAPABILITIES
        .into_iter()
        .zip(states)
        .map(|(capability, state)| CapabilityPreference { capability, state })
        .collect()
}

/// Saved peer row including the endpoint it belongs to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct StoredPeerCapabilities {
    pub(crate) endpoint_id: EndpointId,
    pub(crate) policy: PeerCapabilityPolicy,
}

/// Directional capability wire states for one peer.
pub(crate) type CapabilityWire = Vec<(Capability, CapabilityState)>;

/// Outbound and inbound capability wire states.
pub(crate) type CapabilityWirePair = (CapabilityWire, CapabilityWire);
