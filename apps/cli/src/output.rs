//! Machine-readable CLI output models.

use serde::Serialize;

use mist_linux::DeviceRow;

#[derive(Debug, Serialize)]
pub(crate) struct StatusOutput {
    pub(crate) endpoint_id: String,
    pub(crate) connected: bool,
    pub(crate) devices: usize,
}

#[derive(Debug, Serialize)]
pub(crate) struct DeviceOutput {
    pub(crate) endpoint_id: String,
    pub(crate) display_name: String,
    pub(crate) device_class: String,
    pub(crate) platform: String,
    pub(crate) status: String,
    pub(crate) transport: String,
    pub(crate) selected: bool,
}

impl From<&DeviceRow> for DeviceOutput {
    fn from(device: &DeviceRow) -> Self {
        let (endpoint_id, display_name, device_class, platform, status, transport, selected) =
            device;
        Self {
            endpoint_id: endpoint_id.clone(),
            display_name: display_name.clone(),
            device_class: device_class.clone(),
            platform: platform.clone(),
            status: status.clone(),
            transport: transport.clone(),
            selected: *selected,
        }
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct PairOutput {
    pub(crate) offer: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct CapabilityOutput {
    pub(crate) endpoint_id: String,
    pub(crate) capability: String,
    pub(crate) outbound: String,
    pub(crate) inbound: String,
    pub(crate) peer_outbound: String,
    pub(crate) peer_inbound: String,
}

impl From<&mist_linux::CapabilityRow> for CapabilityOutput {
    fn from(row: &mist_linux::CapabilityRow) -> Self {
        Self {
            endpoint_id: row.0.clone(),
            capability: row.1.clone(),
            outbound: row.2.clone(),
            inbound: row.3.clone(),
            peer_outbound: row.4.clone(),
            peer_inbound: row.5.clone(),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum WatchEvent {
    DeviceChanged {
        endpoint_id: String,
    },
    Notification {
        endpoint_id: String,
        application: String,
        title: String,
        body: String,
    },
    Clipboard {
        endpoint_id: String,
        mime_type: String,
        text: String,
        path: String,
    },
    PairingFailed {
        reason: String,
    },
}

#[cfg(test)]
mod test {
    use super::{CapabilityOutput, DeviceOutput, StatusOutput, WatchEvent};

    #[test]
    fn device_rows_serialize_with_named_fields() {
        let row = (
            "endpoint".to_owned(),
            "laptop".to_owned(),
            "laptop".to_owned(),
            "linux".to_owned(),
            "connected".to_owned(),
            "direct".to_owned(),
            true,
        );
        let value = serde_json::to_value(DeviceOutput::from(&row)).unwrap();
        assert_eq!(value["endpoint_id"], "endpoint");
        assert_eq!(value["display_name"], "laptop");
        assert_eq!(value["device_class"], "laptop");
        assert_eq!(value["platform"], "linux");
        assert_eq!(value["status"], "connected");
        assert_eq!(value["transport"], "direct");
        assert_eq!(value["selected"], true);
    }

    #[test]
    fn status_serializes_as_an_object() {
        let value = serde_json::to_value(StatusOutput {
            endpoint_id: "endpoint".to_owned(),
            connected: true,
            devices: 2,
        })
        .unwrap();
        assert_eq!(value["endpoint_id"], "endpoint");
        assert_eq!(value["connected"], true);
        assert_eq!(value["devices"], 2);
    }

    #[test]
    fn watch_events_carry_a_kind_tag() {
        let value = serde_json::to_value(WatchEvent::PairingFailed {
            reason: "timeout".to_owned(),
        })
        .unwrap();
        assert_eq!(value["kind"], "pairing_failed");
        assert_eq!(value["reason"], "timeout");
    }

    #[test]
    fn capability_rows_serialize_with_named_fields() {
        let row = (
            "peer".to_owned(),
            "notifications".to_owned(),
            "disabled".to_owned(),
            "enabled".to_owned(),
            "enabled".to_owned(),
            "disabled".to_owned(),
        );
        let value = serde_json::to_value(CapabilityOutput::from(&row)).unwrap();
        assert_eq!(value["endpoint_id"], "peer");
        assert_eq!(value["capability"], "notifications");
        assert_eq!(value["outbound"], "disabled");
        assert_eq!(value["peer_inbound"], "disabled");
    }
}
