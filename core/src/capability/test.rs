use std::str::FromStr;

use iroh::SecretKey;

use super::{ALL_CAPABILITIES, CapabilityRegistry, PeerCapabilityPolicy, preferences};
use crate::{Capability, CapabilityDirection, CapabilityState};

fn endpoint(seed: u8) -> iroh::EndpointId {
    SecretKey::from_bytes(&[seed; 32]).public()
}

#[test]
fn defaults_enable_every_capability_and_support() {
    let registry = CapabilityRegistry::new(Vec::new());
    for capability in ALL_CAPABILITIES {
        assert!(registry.supports(capability));
        assert!(registry.enabled(capability));
    }
    let peer = endpoint(9);
    assert_eq!(
        registry.advertised_states(peer),
        ([CapabilityState::Enabled; 4], [CapabilityState::Enabled; 4])
    );
}

#[test]
fn per_peer_preferences_block_only_their_direction() {
    let registry = CapabilityRegistry::new(Vec::new());
    let peer = endpoint(1);
    registry.load_peer(super::StoredPeerCapabilities {
        endpoint_id: peer,
        policy: PeerCapabilityPolicy::enabled(),
    });
    registry.set_preference(
        peer,
        Capability::Notifications,
        CapabilityDirection::Outbound,
        CapabilityState::Disabled,
    );

    assert!(!registry.allows_outbound(peer, Capability::Notifications));
    assert!(registry.allows_inbound(peer, Capability::Notifications));
    assert!(registry.allows_outbound(peer, Capability::Clipboard));
}

#[test]
fn peer_inbound_opt_out_blocks_outbound_without_affecting_inbound() {
    let registry = CapabilityRegistry::new(Vec::new());
    let peer = endpoint(2);
    let mut inbound = [CapabilityState::Enabled; 4];
    inbound[super::capability_index(Capability::Notifications)] = CapabilityState::Disabled;
    registry.replace_peer_snapshot(peer, [CapabilityState::Enabled; 4], inbound);

    assert!(!registry.allows_outbound(peer, Capability::Notifications));
    assert!(registry.allows_inbound(peer, Capability::Notifications));
    assert!(registry.allows_outbound(peer, Capability::Media));
}

#[test]
fn global_disable_blocks_both_directions() {
    let registry = CapabilityRegistry::new(Vec::new());
    let peer = endpoint(3);
    registry.replace_peer_snapshot(
        peer,
        [CapabilityState::Enabled; 4],
        [CapabilityState::Enabled; 4],
    );
    registry.set_enabled(Capability::Clipboard, false);

    assert!(!registry.allows_outbound(peer, Capability::Clipboard));
    assert!(!registry.allows_inbound(peer, Capability::Clipboard));
}

#[test]
fn unsupported_capabilities_are_disabled_and_not_mutable() {
    let registry = CapabilityRegistry::new([Capability::Files]);
    assert!(!registry.supports(Capability::Files));
    assert!(!registry.enabled(Capability::Files));
    assert!(!registry.set_enabled(Capability::Files, true));
}

#[test]
fn legacy_peer_without_snapshot_keeps_enabled_behavior() {
    let registry = CapabilityRegistry::new(Vec::new());
    let peer = endpoint(4);
    registry.load_peer(super::StoredPeerCapabilities {
        endpoint_id: peer,
        policy: PeerCapabilityPolicy::enabled(),
    });

    assert!(registry.allows_outbound(peer, Capability::Notifications));
    assert!(registry.allows_inbound(peer, Capability::Clipboard));
}

#[test]
fn preference_lists_cover_every_capability() {
    let preferences = preferences([CapabilityState::Disabled; 4]);
    assert_eq!(preferences.len(), 4);
    assert!(
        preferences
            .iter()
            .all(|preference| preference.state == CapabilityState::Disabled)
    );
}

#[test]
fn invalid_endpoint_strings_are_rejected() {
    assert!(iroh::EndpointId::from_str("not-an-endpoint").is_err());
}
