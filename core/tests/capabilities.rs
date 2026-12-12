use std::sync::Arc;
use std::time::Duration;

use mist_app_contract::{
    Capability, CapabilityDirection, CapabilityState, DeviceClass, DeviceInfo, MistApp,
    Notification, NotificationKind, Platform,
};
use mist_core::host::MistFactory;
use tempfile::TempDir;

fn device(name: &str) -> DeviceInfo {
    DeviceInfo {
        display_name: name.to_owned(),
        device_class: DeviceClass::Desktop,
        platform: Platform::Linux,
    }
}

async fn runtime(directory: &TempDir, name: &str) -> Arc<dyn MistApp> {
    MistFactory::new(directory.path(), device(name))
        .unwrap()
        .local_only()
        .create()
        .await
        .unwrap()
}

async fn pair(creator: &Arc<dyn MistApp>, invited: &Arc<dyn MistApp>) {
    let offer = creator.pairing().initiate().unwrap();
    let waiting = {
        let pairing = creator.pairing();
        tokio::spawn(async move { pairing.wait_for_peer().await })
    };
    invited.pairing().accept(offer).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

async fn wait_for_peer_state(
    observer: &Arc<dyn MistApp>,
    target: &Arc<dyn MistApp>,
    capability: Capability,
    direction: CapabilityDirection,
    expected: CapabilityState,
) {
    for _ in 0..50 {
        let peer = observer.capabilities().peer(target.endpoint_id()).unwrap();
        let states = match direction {
            CapabilityDirection::Outbound => peer.peer_outbound,
            CapabilityDirection::Inbound => peer.peer_inbound,
        };
        if states
            .iter()
            .any(|preference| preference.capability == capability && preference.state == expected)
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!(
        "peer capability state did not propagate: {:?}",
        observer.capabilities().peer(target.endpoint_id()).unwrap()
    );
}

fn notification(id: &str) -> Notification {
    Notification {
        id: id.to_owned(),
        application: "Capability tests".to_owned(),
        title: id.to_owned(),
        body: "body".to_owned(),
        timestamp_ms: 1,
        silent: true,
        kind: NotificationKind::Message,
        app_icon: None,
        image: None,
        actions: Vec::new(),
    }
}

#[tokio::test]
async fn peer_inbound_opt_out_prevents_outbound_scheduling() {
    let left_dir = TempDir::new().unwrap();
    let right_dir = TempDir::new().unwrap();
    let left = runtime(&left_dir, "left").await;
    let right = runtime(&right_dir, "right").await;
    pair(&left, &right).await;

    right
        .capabilities()
        .set_preference(
            left.endpoint_id(),
            Capability::Notifications,
            CapabilityDirection::Inbound,
            CapabilityState::Disabled,
        )
        .unwrap();
    wait_for_peer_state(
        &left,
        &right,
        Capability::Notifications,
        CapabilityDirection::Inbound,
        CapabilityState::Disabled,
    )
    .await;

    let incoming = right.notification_channel().subscribe();
    let error = left
        .notification_channel()
        .push(notification("blocked"), Vec::new())
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        mist_app_contract::NotificationError::NoSelectedDevices
    ));
    assert!(
        tokio::time::timeout(Duration::from_millis(300), incoming.next())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn local_outbound_opt_out_blocks_only_that_direction() {
    let left_dir = TempDir::new().unwrap();
    let right_dir = TempDir::new().unwrap();
    let left = runtime(&left_dir, "left").await;
    let right = runtime(&right_dir, "right").await;
    pair(&left, &right).await;

    left.capabilities()
        .set_preference(
            right.endpoint_id(),
            Capability::Clipboard,
            CapabilityDirection::Outbound,
            CapabilityState::Disabled,
        )
        .unwrap();

    let error = left
        .clipboard()
        .push(
            mist_app_contract::ClipboardContent::Text {
                text: "blocked".to_owned(),
            },
            Vec::new(),
        )
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        mist_app_contract::ClipboardError::FeatureDisabled
            | mist_app_contract::ClipboardError::NoSelectedDevices
    ));
}

#[tokio::test]
async fn explicit_ineligible_target_fails_the_whole_send() {
    let left_dir = TempDir::new().unwrap();
    let right_dir = TempDir::new().unwrap();
    let left = runtime(&left_dir, "left").await;
    let right = runtime(&right_dir, "right").await;
    pair(&left, &right).await;

    right
        .capabilities()
        .set_preference(
            left.endpoint_id(),
            Capability::Notifications,
            CapabilityDirection::Inbound,
            CapabilityState::Disabled,
        )
        .unwrap();
    wait_for_peer_state(
        &left,
        &right,
        Capability::Notifications,
        CapabilityDirection::Inbound,
        CapabilityState::Disabled,
    )
    .await;

    let error = left
        .notification_channel()
        .push(notification("explicit"), vec![right.endpoint_id()])
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        mist_app_contract::NotificationError::IneligibleTarget { .. }
    ));
}

#[tokio::test]
async fn queued_content_is_dropped_when_peer_becomes_ineligible() {
    let left_dir = TempDir::new().unwrap();
    let right_dir = TempDir::new().unwrap();
    let left = runtime(&left_dir, "left").await;
    let right = runtime(&right_dir, "right").await;
    pair(&left, &right).await;

    left.device_manager()
        .disconnect(right.endpoint_id())
        .unwrap();
    let incoming = right.notification_channel().subscribe();
    left.notification_channel()
        .push(notification("queued"), Vec::new())
        .await
        .unwrap();

    right
        .capabilities()
        .set_preference(
            left.endpoint_id(),
            Capability::Notifications,
            CapabilityDirection::Inbound,
            CapabilityState::Disabled,
        )
        .unwrap();
    wait_for_peer_state(
        &left,
        &right,
        Capability::Notifications,
        CapabilityDirection::Inbound,
        CapabilityState::Disabled,
    )
    .await;
    left.device_manager()
        .connect(right.endpoint_id())
        .await
        .unwrap();

    assert!(
        tokio::time::timeout(Duration::from_millis(500), incoming.next())
            .await
            .is_err()
    );
}
