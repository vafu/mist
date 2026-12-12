use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, PoisonError};

use iroh::EndpointId;

use super::{ALL_CAPABILITIES, PeerCapabilityPolicy, StoredPeerCapabilities};
use crate::{Capability, CapabilityDirection, CapabilityState};

#[derive(Debug)]
pub(crate) struct CapabilityRegistry {
    local: Mutex<[bool; 4]>,
    unsupported: HashSet<Capability>,
    peers: Mutex<HashMap<EndpointId, PeerCapabilityPolicy>>,
}

impl CapabilityRegistry {
    pub(crate) fn new(unsupported: impl IntoIterator<Item = Capability>) -> Self {
        Self {
            local: Mutex::new([true; 4]),
            unsupported: unsupported.into_iter().collect(),
            peers: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn supports(&self, capability: Capability) -> bool {
        !self.unsupported.contains(&capability)
    }

    pub(crate) fn enabled(&self, capability: Capability) -> bool {
        self.supports(capability)
            && self.local.lock().unwrap_or_else(PoisonError::into_inner)
                [super::capability_index(capability)]
    }

    pub(crate) fn set_enabled(&self, capability: Capability, enabled: bool) -> bool {
        if !self.supports(capability) {
            return false;
        }
        let mut local = self.local.lock().unwrap_or_else(PoisonError::into_inner);
        let index = super::capability_index(capability);
        let changed = local[index] != enabled;
        local[index] = enabled;
        changed
    }

    pub(crate) fn load_peer(&self, stored: StoredPeerCapabilities) {
        self.peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(stored.endpoint_id, stored.policy);
    }

    pub(crate) fn peer(&self, endpoint_id: EndpointId) -> Option<PeerCapabilityPolicy> {
        self.peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&endpoint_id)
            .cloned()
    }

    pub(crate) fn peers(&self) -> Vec<(EndpointId, PeerCapabilityPolicy)> {
        self.peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(endpoint_id, policy)| (*endpoint_id, policy.clone()))
            .collect()
    }

    pub(crate) fn set_preference(
        &self,
        endpoint_id: EndpointId,
        capability: Capability,
        direction: CapabilityDirection,
        state: CapabilityState,
    ) -> PeerCapabilityPolicy {
        let mut peers = self.peers.lock().unwrap_or_else(PoisonError::into_inner);
        let policy = peers
            .entry(endpoint_id)
            .or_insert_with(PeerCapabilityPolicy::enabled);
        policy.set_state(capability, direction, state);
        policy.clone()
    }

    /// Returns the effective outbound and inbound states advertised to one peer.
    pub(crate) fn advertised_states(
        &self,
        endpoint_id: EndpointId,
    ) -> ([CapabilityState; 4], [CapabilityState; 4]) {
        let policy = self
            .peer(endpoint_id)
            .unwrap_or_else(PeerCapabilityPolicy::enabled);
        let mut outbound = [CapabilityState::Disabled; 4];
        let mut inbound = [CapabilityState::Disabled; 4];
        for capability in ALL_CAPABILITIES {
            let index = super::capability_index(capability);
            if self.supports(capability) && self.enabled(capability) {
                outbound[index] = policy.outbound[index];
                inbound[index] = policy.inbound[index];
            }
        }
        (outbound, inbound)
    }

    pub(crate) fn replace_peer_snapshot(
        &self,
        endpoint_id: EndpointId,
        peer_outbound: [CapabilityState; 4],
        peer_inbound: [CapabilityState; 4],
    ) -> PeerCapabilityPolicy {
        let mut peers = self.peers.lock().unwrap_or_else(PoisonError::into_inner);
        let policy = peers
            .entry(endpoint_id)
            .or_insert_with(PeerCapabilityPolicy::enabled);
        policy.peer_outbound = peer_outbound;
        policy.peer_inbound = peer_inbound;
        policy.peer_advertised = true;
        policy.clone()
    }

    /// Returns whether this device may send `capability` to a peer.
    pub(crate) fn allows_outbound(&self, endpoint_id: EndpointId, capability: Capability) -> bool {
        if !self.supports(capability) || !self.enabled(capability) {
            return false;
        }
        self.peer(endpoint_id).is_some_and(|policy| {
            policy.outbound[super::capability_index(capability)].is_enabled()
                && (!policy.peer_advertised
                    || policy.peer_inbound[super::capability_index(capability)].is_enabled())
        })
    }

    /// Returns whether this device may accept `capability` from a peer.
    pub(crate) fn allows_inbound(&self, endpoint_id: EndpointId, capability: Capability) -> bool {
        if !self.supports(capability) || !self.enabled(capability) {
            return false;
        }
        self.peer(endpoint_id).is_some_and(|policy| {
            policy.inbound[super::capability_index(capability)].is_enabled()
                && (!policy.peer_advertised
                    || policy.peer_outbound[super::capability_index(capability)].is_enabled())
        })
    }
}
