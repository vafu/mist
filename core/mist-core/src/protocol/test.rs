use std::net::SocketAddr;

use iroh::{EndpointAddr, SecretKey, TransportAddr};
use mist_sdk::{DeviceClass, DeviceInfo, Platform};

use super::wire::{ControlFrame, control_frame};
use super::{
    address_snapshot, decode_address_snapshot, decode_session_hello, message_name, session_hello,
};

fn device() -> DeviceInfo {
    DeviceInfo {
        display_name: "test device".to_owned(),
        device_class: DeviceClass::Desktop,
        platform: Platform::Linux,
    }
}

#[test]
fn session_hello_round_trips_device_and_addresses() {
    let id = SecretKey::generate().public();
    let address = TransportAddr::Ip(SocketAddr::from(([127, 0, 0, 1], 4242)));
    let endpoint = EndpointAddr::from_parts(id, [address.clone()]);
    let hello = session_hello(&device(), endpoint);
    let decoded = decode_session_hello(hello).unwrap();
    assert_eq!(decoded.device, device());
    assert_eq!(decoded.addresses, vec![address]);
}

#[test]
fn address_snapshot_round_trips() {
    let address = TransportAddr::Ip(SocketAddr::from(([10, 0, 0, 1], 1234)));
    let snapshot = address_snapshot(7, [address.clone()]);
    assert_eq!(snapshot.revision, 7);
    let decoded = decode_address_snapshot(snapshot).unwrap();
    assert_eq!(decoded, vec![address]);
}

#[test]
fn message_names_describe_core_control_messages() {
    let frame = ControlFrame {
        body: Some(control_frame::Body::AddressSnapshot(address_snapshot(
            1,
            Vec::new(),
        ))),
    };
    let body = frame.body.unwrap();
    assert_eq!(message_name(&body), "address snapshot");
}
