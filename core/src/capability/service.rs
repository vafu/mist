use std::str::FromStr;
use std::sync::Arc;

use async_trait::async_trait;
use iroh::EndpointId;

use super::{ALL_CAPABILITIES, PeerCapabilityPolicy, preferences};
use crate::runtime::Session;
use crate::{
    Capabilities, Capability, CapabilityDirection, CapabilityError, CapabilityState,
    LocalCapability, PeerCapabilities,
};

#[derive(Clone, Debug)]
pub(crate) struct IrohCapabilities {
    session: Arc<Session>,
}

impl IrohCapabilities {
    pub(crate) fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    fn endpoint(endpoint_id: &str) -> Result<EndpointId, CapabilityError> {
        EndpointId::from_str(endpoint_id).map_err(|error| CapabilityError::InvalidEndpointId {
            reason: error.to_string(),
        })
    }

    fn known(&self, endpoint_id: EndpointId) -> Result<(), CapabilityError> {
        if self.session.contains_device(endpoint_id) {
            Ok(())
        } else {
            Err(CapabilityError::UnknownDevice {
                endpoint_id: endpoint_id.to_string(),
            })
        }
    }

    fn peer_capabilities(
        endpoint_id: EndpointId,
        policy: &PeerCapabilityPolicy,
    ) -> PeerCapabilities {
        PeerCapabilities {
            endpoint_id: endpoint_id.to_string(),
            outbound: preferences(policy.outbound),
            inbound: preferences(policy.inbound),
            peer_outbound: preferences(policy.peer_outbound),
            peer_inbound: preferences(policy.peer_inbound),
        }
    }
}

#[async_trait]
impl Capabilities for IrohCapabilities {
    fn local(&self) -> Vec<LocalCapability> {
        ALL_CAPABILITIES
            .into_iter()
            .map(|capability| LocalCapability {
                capability,
                supported: self.session.capability_registry().supports(capability),
                enabled: self.session.capability_registry().enabled(capability),
            })
            .collect()
    }

    fn peer(&self, endpoint_id: String) -> Result<PeerCapabilities, CapabilityError> {
        let endpoint_id = Self::endpoint(&endpoint_id)?;
        self.known(endpoint_id)?;
        let policy = self
            .session
            .capability_registry()
            .peer(endpoint_id)
            .unwrap_or_else(PeerCapabilityPolicy::enabled);
        Ok(Self::peer_capabilities(endpoint_id, &policy))
    }

    fn peers(&self) -> Vec<PeerCapabilities> {
        self.session
            .capability_registry()
            .peers()
            .into_iter()
            .map(|(endpoint_id, policy)| Self::peer_capabilities(endpoint_id, &policy))
            .collect()
    }

    fn set_local(&self, capability: Capability, enabled: bool) -> Result<(), CapabilityError> {
        if !self.session.capability_registry().supports(capability) {
            return Err(CapabilityError::FeatureDisabled {
                capability: capability.id().to_owned(),
            });
        }
        self.session
            .state_store()
            .set_local_capability(capability, enabled)
            .map_err(|error| CapabilityError::Storage {
                reason: error.to_string(),
            })?;
        self.session
            .capability_registry()
            .set_enabled(capability, enabled);
        self.session.publish_capability_change();
        Ok(())
    }

    fn set_preference(
        &self,
        endpoint_id: String,
        capability: Capability,
        direction: CapabilityDirection,
        state: CapabilityState,
    ) -> Result<(), CapabilityError> {
        let endpoint_id = Self::endpoint(&endpoint_id)?;
        self.known(endpoint_id)?;
        self.session
            .state_store()
            .set_peer_capability_preference(endpoint_id, capability, direction, state)
            .map_err(|error| CapabilityError::Storage {
                reason: error.to_string(),
            })?;
        self.session.capability_registry().set_preference(
            endpoint_id,
            capability,
            direction,
            state,
        );
        if direction == CapabilityDirection::Outbound && !state.is_enabled() {
            self.session
                .outbox()
                .retain_eligible(endpoint_id, |candidate| {
                    self.session
                        .capability_registry()
                        .allows_outbound(endpoint_id, candidate)
                });
        }
        self.session.publish_capability_change();
        Ok(())
    }
}
