#![allow(clippy::missing_errors_doc)]
#![allow(clippy::unused_self)]
//! Bidirectional notification extension for Mist.
//!
//! The extension owns notification tracking; the core host only carries
//! opaque channel frames over the `notifications` channel.

use std::collections::{HashMap, HashSet};
use std::fmt::Debug;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use mist_ext_blobs::{BlobService, LeasedBlob};
use mist_sdk::{ChannelError, ChannelHandler, DeviceInfo, Extension, Host};
use prost::Message;
use thiserror::Error;
use tokio::sync::broadcast;

#[allow(clippy::all, clippy::pedantic)]
mod wire {
    include!(concat!(env!("OUT_DIR"), "/mist.v1.rs"));
}

/// A platform notification transported between paired Mist devices.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Notification {
    pub id: String,
    pub application: String,
    pub title: String,
    pub body: String,
    pub timestamp_ms: i64,
    pub silent: bool,
    pub kind: NotificationKind,
    pub app_icon: Option<NotificationImage>,
    pub image: Option<NotificationImage>,
    pub actions: Vec<NotificationAction>,
}

#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotificationKind {
    Message,
    Media,
    Other,
}

/// An image attached to a notification.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NotificationImage {
    pub mime_type: String,
    pub path: String,
}

/// One actionable button attached to a notification.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NotificationAction {
    pub id: String,
    pub label: String,
}

/// Notification received from an authenticated peer.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReceivedNotification {
    pub source_endpoint_id: String,
    pub source_device: DeviceInfo,
    pub notification: Notification,
}

/// An action the user activated on a remote notification.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActivatedNotificationAction {
    pub source_endpoint_id: String,
    pub notification_id: String,
    pub action_id: String,
}

/// A notification this device sent which the receiving peer is done with.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConsumedNotification {
    pub source_endpoint_id: String,
    pub notification_id: String,
}

/// Failure while sending or receiving notifications.
#[cfg_attr(feature = "ffi", derive(uniffi::Error))]
#[derive(Debug, Error)]
pub enum NotificationError {
    #[error("invalid endpoint ID: {reason}")]
    InvalidEndpointId { reason: String },
    #[error("unknown paired device {endpoint_id}")]
    UnknownDevice { endpoint_id: String },
    #[error("no device is selected")]
    NoSelectedDevices,
    #[error("device {endpoint_id} is disconnected")]
    Disconnected { endpoint_id: String },
    #[error("notification transport failed: {reason}")]
    Transport { reason: String },
    #[error("the Mist notification stream is closed")]
    Closed,
    #[error("notification subscriber missed {count} events")]
    Lagged { count: u64 },
    #[error("notification {notification_id} is no longer available")]
    UnknownNotification { notification_id: String },
    #[error("action {action_id} is not available on notification {notification_id}")]
    UnknownAction {
        notification_id: String,
        action_id: String,
    },
    #[error("notification executor failed: {reason}")]
    Executor { reason: String },
}

/// Event-driven stream of remote notifications.
#[async_trait]
pub trait NotificationEventStream: Send + Sync + Debug {
    async fn next(&self) -> Result<ReceivedNotification, NotificationError>;
}

/// Event-driven stream of actions activated on notifications this device sent.
#[async_trait]
pub trait NotificationActivationStream: Send + Sync + Debug {
    async fn next(&self) -> Result<ActivatedNotificationAction, NotificationError>;
}

/// Event-driven stream of notifications this device sent that peers consumed.
#[async_trait]
pub trait NotificationConsumedStream: Send + Sync + Debug {
    async fn next(&self) -> Result<ConsumedNotification, NotificationError>;
}

/// Sends notifications and creates reactive receive streams.
#[async_trait]
pub trait NotificationChannel: Send + Sync + Debug {
    async fn push(
        &self,
        notification: Notification,
        targets: Vec<String>,
    ) -> Result<(), NotificationError>;

    fn subscribe(&self) -> Arc<dyn NotificationEventStream>;

    async fn activate(
        &self,
        source_endpoint_id: String,
        notification_id: String,
        action_id: String,
    ) -> Result<(), NotificationError>;

    async fn consume(
        &self,
        source_endpoint_id: String,
        notification_id: String,
    ) -> Result<(), NotificationError>;

    async fn retract(&self, notification_id: String) -> Result<(), NotificationError>;

    fn subscribe_activations(&self) -> Arc<dyn NotificationActivationStream>;

    fn subscribe_consumed(&self) -> Arc<dyn NotificationConsumedStream>;
}

const CHANNEL: &str = "notifications";
const MAX_TRACKED_NOTIFICATIONS: usize = 256;
const MAX_NOTIFICATION_ACTIONS: usize = 8;
const MAX_NOTIFICATION_ACTION_ID: usize = 128;
const MAX_NOTIFICATION_ACTION_LABEL: usize = 128;
const MAX_NOTIFICATION_ICON_BYTES: u64 = 512 * 1024;
const MAX_NOTIFICATION_IMAGE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_ACTIVE_LEASES: usize = 64;

/// Extension implementation attached to a Mist runtime.
#[derive(Debug)]
pub struct NotificationsExtension {
    shared: Arc<Shared>,
    channel: Arc<NotificationsChannel>,
}

impl NotificationsExtension {
    #[must_use]
    pub fn new(blobs: Arc<dyn BlobService>, download_directory: PathBuf) -> Arc<Self> {
        let shared = Arc::new(Shared::new(blobs, download_directory));
        let channel = Arc::new(NotificationsChannel {
            shared: Arc::clone(&shared),
        });
        Arc::new(Self { shared, channel })
    }

    /// Returns the notification service after [`Extension::attach`] ran.
    #[must_use]
    pub fn channel(&self) -> Arc<dyn NotificationChannel> {
        self.channel.clone()
    }
}

#[async_trait]
impl Extension for NotificationsExtension {
    fn descriptor(&self) -> mist_sdk::ExtensionDescriptor {
        mist_sdk::ExtensionDescriptor {
            id: "notifications".to_owned(),
            version: "1".to_owned(),
            channels: vec![CHANNEL.to_owned()],
            protocols: Vec::new(),
        }
    }

    async fn attach(&self, host: Arc<dyn Host>) -> Result<(), mist_sdk::HostError> {
        *self
            .shared
            .host
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(host.clone());
        let handler: Arc<dyn ChannelHandler> = Arc::new(NotificationsHandler {
            shared: Arc::clone(&self.shared),
        });
        host.attach_channel(CHANNEL.to_owned(), handler)
    }

    async fn shutdown(&self) -> Result<(), mist_sdk::HostError> {
        self.shared.release_all_leases();
        *self
            .shared
            .tracking
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Tracking::default();
        Ok(())
    }
}

#[derive(Debug, Default)]
struct Tracking {
    sent_notifications: HashMap<String, Vec<String>>,
    notification_recipients: HashMap<String, Vec<String>>,
    received_notifications: HashSet<(String, String)>,
}

#[derive(Debug)]
struct Shared {
    host: Mutex<Option<Arc<dyn Host>>>,
    blobs: Arc<dyn BlobService>,
    download_directory: PathBuf,
    notifications: broadcast::Sender<ReceivedNotification>,
    activations: broadcast::Sender<ActivatedNotificationAction>,
    consumed: broadcast::Sender<ConsumedNotification>,
    tracking: Mutex<Tracking>,
    leases: Mutex<Vec<LeasedBlob>>,
}

impl Shared {
    fn new(blobs: Arc<dyn BlobService>, download_directory: PathBuf) -> Self {
        let (notifications, _) = broadcast::channel(256);
        let (activations, _) = broadcast::channel(64);
        let (consumed, _) = broadcast::channel(64);
        Self {
            host: Mutex::new(None),
            blobs,
            download_directory,
            notifications,
            activations,
            consumed,
            tracking: Mutex::new(Tracking::default()),
            leases: Mutex::new(Vec::new()),
        }
    }

    fn host(&self) -> Result<Arc<dyn Host>, NotificationError> {
        self.host
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| NotificationError::Transport {
                reason: "extension is not attached".to_owned(),
            })
    }

    fn keep_lease(&self, lease: LeasedBlob) {
        let mut leases = self.leases.lock().unwrap_or_else(PoisonError::into_inner);
        while leases.len() >= MAX_ACTIVE_LEASES {
            if let Some(oldest) = leases.first().cloned() {
                leases.remove(0);
                self.blobs.release(oldest.lease_id);
            } else {
                break;
            }
        }
        leases.push(lease);
    }

    fn release_all_leases(&self) {
        let leases =
            std::mem::take(&mut *self.leases.lock().unwrap_or_else(PoisonError::into_inner));
        for lease in leases {
            self.blobs.release(lease.lease_id);
        }
    }

    fn resolve_targets(
        &self,
        host: &Arc<dyn Host>,
        targets: Vec<String>,
    ) -> Result<Vec<String>, NotificationError> {
        let devices = host.device_manager().list();
        if targets.is_empty() {
            let selected = devices
                .into_iter()
                .filter(|device| device.selected)
                .map(|device| device.endpoint_id)
                .collect::<Vec<_>>();
            if selected.is_empty() {
                return Err(NotificationError::NoSelectedDevices);
            }
            return Ok(selected);
        }
        for target in &targets {
            if !devices.iter().any(|device| &device.endpoint_id == target) {
                return Err(NotificationError::UnknownDevice {
                    endpoint_id: target.clone(),
                });
            }
        }
        Ok(targets)
    }

    fn remember_sent(&self, notification: &Notification) {
        let mut tracking = self.tracking.lock().unwrap_or_else(PoisonError::into_inner);
        if tracking.sent_notifications.len() >= MAX_TRACKED_NOTIFICATIONS {
            tracking.sent_notifications.clear();
        }
        tracking.sent_notifications.insert(
            notification.id.clone(),
            notification
                .actions
                .iter()
                .map(|action| action.id.clone())
                .collect(),
        );
    }

    fn receive_activation(
        &self,
        source: &str,
        wire: wire::NotificationActionActivated,
    ) -> Result<(), ChannelError> {
        let tracking = self.tracking.lock().unwrap_or_else(PoisonError::into_inner);
        let is_recipient = tracking
            .notification_recipients
            .get(&wire.notification_id)
            .is_some_and(|recipients| recipients.iter().any(|r| r == source));
        let has_action = tracking
            .sent_notifications
            .get(&wire.notification_id)
            .is_some_and(|actions| actions.contains(&wire.action_id));
        if !is_recipient || !has_action {
            return Err(ChannelError::new(
                mist_sdk::ChannelErrorCode::Rejected,
                "notification activation is not allowed for this source",
            ));
        }
        drop(tracking);
        let _ = self.activations.send(ActivatedNotificationAction {
            source_endpoint_id: source.to_owned(),
            notification_id: wire.notification_id,
            action_id: wire.action_id,
        });
        Ok(())
    }

    fn receive_consumed(&self, source: &str, wire: wire::NotificationConsumed) {
        let mut tracking = self.tracking.lock().unwrap_or_else(PoisonError::into_inner);
        let owned_by_peer = tracking
            .notification_recipients
            .get(&wire.notification_id)
            .is_some_and(|recipients| recipients.iter().any(|r| r == source));
        let owned = owned_by_peer
            && tracking
                .sent_notifications
                .remove(&wire.notification_id)
                .is_some();
        let received = tracking
            .received_notifications
            .remove(&(source.to_owned(), wire.notification_id.clone()));
        if !owned && !received {
            return;
        }
        if owned {
            tracking
                .notification_recipients
                .remove(&wire.notification_id);
        }
        drop(tracking);
        let _ = self.consumed.send(ConsumedNotification {
            source_endpoint_id: source.to_owned(),
            notification_id: wire.notification_id,
        });
    }
}

#[derive(Clone, Debug)]
struct NotificationsChannel {
    shared: Arc<Shared>,
}

impl NotificationsChannel {
    fn check_paired(&self, endpoint_id: &str) -> Result<String, NotificationError> {
        let host = self.shared.host()?;
        if !host
            .device_manager()
            .list()
            .iter()
            .any(|device| device.endpoint_id == endpoint_id)
        {
            return Err(NotificationError::UnknownDevice {
                endpoint_id: endpoint_id.to_owned(),
            });
        }
        Ok(endpoint_id.to_owned())
    }

    async fn encode_image(
        &self,
        _host: &Arc<dyn Host>,
        image: &NotificationImage,
        limit: u64,
        targets: &[String],
    ) -> Result<wire::NotificationImage, NotificationError> {
        validate_mime_type(&image.mime_type).map_err(|error| NotificationError::Transport {
            reason: error.to_owned(),
        })?;
        let size = std::fs::metadata(&image.path)
            .map_err(|error| NotificationError::Transport {
                reason: error.to_string(),
            })?
            .len();
        if size > limit {
            return Err(NotificationError::Transport {
                reason: format!("attachment exceeds {limit} bytes"),
            });
        }
        let blob = self
            .shared
            .blobs
            .import_file(PathBuf::from(&image.path))
            .await
            .map_err(|error| NotificationError::Transport {
                reason: error.to_string(),
            })?;
        let hash_bytes = self.shared.blobs.hash_raw(&blob.hash).map_err(|error| {
            NotificationError::Transport {
                reason: error.to_string(),
            }
        })?;
        for target in targets {
            self.shared.blobs.authorize(target, &blob.hash);
        }
        let wire_image = wire::NotificationImage {
            mime_type: image.mime_type.clone(),
            size,
            sha256: hash_bytes,
            ticket: blob.ticket.clone(),
        };
        self.shared.keep_lease(blob);
        Ok(wire_image)
    }

    async fn encode_images(
        &self,
        host: &Arc<dyn Host>,
        notification: &Notification,
        targets: &[String],
    ) -> Result<wire::Notification, NotificationError> {
        let mut frame = encode_notification(notification);
        if let Some(icon) = notification.app_icon.as_ref() {
            frame.app_icon = Some(
                self.encode_image(host, icon, MAX_NOTIFICATION_ICON_BYTES, targets)
                    .await?,
            );
        }
        if let Some(image) = notification.image.as_ref() {
            frame.image = Some(
                self.encode_image(host, image, MAX_NOTIFICATION_IMAGE_BYTES, targets)
                    .await?,
            );
        }
        Ok(frame)
    }
}

#[async_trait]
impl NotificationChannel for NotificationsChannel {
    async fn push(
        &self,
        notification: Notification,
        targets: Vec<String>,
    ) -> Result<(), NotificationError> {
        if notification.kind == NotificationKind::Media {
            return Ok(());
        }
        validate_notification(&notification)
            .map_err(|reason| NotificationError::Transport { reason })?;
        let host = self.shared.host()?;
        let targets = self.shared.resolve_targets(&host, targets)?;
        self.shared.remember_sent(&notification);
        {
            let mut tracking = self
                .shared
                .tracking
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if tracking.notification_recipients.len() >= MAX_TRACKED_NOTIFICATIONS {
                tracking.notification_recipients.clear();
            }
            tracking
                .notification_recipients
                .insert(notification.id.clone(), targets.clone());
        }
        let frame = self.encode_images(&host, &notification, &targets).await?;
        let bytes = wire::NotificationFrame {
            body: Some(wire::notification_frame::Body::Notification(frame)),
        }
        .encode_to_vec();
        for target in targets {
            host.send(
                target,
                CHANNEL.to_owned(),
                bytes.clone(),
                Some(notification.id.clone()),
            )
            .await
            .map_err(|error| NotificationError::Transport {
                reason: error.to_string(),
            })?;
        }
        Ok(())
    }

    fn subscribe(&self) -> Arc<dyn NotificationEventStream> {
        Arc::new(NotificationStream {
            receiver: Arc::new(tokio::sync::Mutex::new(
                self.shared.notifications.subscribe(),
            )),
        })
    }

    async fn activate(
        &self,
        source_endpoint_id: String,
        notification_id: String,
        action_id: String,
    ) -> Result<(), NotificationError> {
        let host = self.shared.host()?;
        let source = self.check_paired(&source_endpoint_id)?;
        let bytes = wire::NotificationFrame {
            body: Some(wire::notification_frame::Body::ActionActivated(
                wire::NotificationActionActivated {
                    notification_id,
                    action_id,
                },
            )),
        }
        .encode_to_vec();
        host.send(source, CHANNEL.to_owned(), bytes, None)
            .await
            .map_err(|error| NotificationError::Transport {
                reason: error.to_string(),
            })
    }

    async fn consume(
        &self,
        source_endpoint_id: String,
        notification_id: String,
    ) -> Result<(), NotificationError> {
        let host = self.shared.host()?;
        let source = self.check_paired(&source_endpoint_id)?;
        host.cancel_pending(source.clone(), CHANNEL.to_owned(), notification_id.clone());
        let bytes = wire::NotificationFrame {
            body: Some(wire::notification_frame::Body::Consumed(
                wire::NotificationConsumed { notification_id },
            )),
        }
        .encode_to_vec();
        host.send(source, CHANNEL.to_owned(), bytes, None)
            .await
            .map_err(|error| NotificationError::Transport {
                reason: error.to_string(),
            })
    }

    async fn retract(&self, notification_id: String) -> Result<(), NotificationError> {
        let host = self.shared.host()?;
        let recipients = self
            .shared
            .tracking
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .notification_recipients
            .remove(&notification_id)
            .unwrap_or_default();
        self.shared
            .tracking
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .sent_notifications
            .remove(&notification_id);
        let bytes = wire::NotificationFrame {
            body: Some(wire::notification_frame::Body::Consumed(
                wire::NotificationConsumed {
                    notification_id: notification_id.clone(),
                },
            )),
        }
        .encode_to_vec();
        for recipient in recipients {
            host.cancel_pending(
                recipient.clone(),
                CHANNEL.to_owned(),
                notification_id.clone(),
            );
            let _ = host
                .send(recipient, CHANNEL.to_owned(), bytes.clone(), None)
                .await;
        }
        Ok(())
    }

    fn subscribe_activations(&self) -> Arc<dyn NotificationActivationStream> {
        Arc::new(ActivationStream {
            receiver: Arc::new(tokio::sync::Mutex::new(self.shared.activations.subscribe())),
        })
    }

    fn subscribe_consumed(&self) -> Arc<dyn NotificationConsumedStream> {
        Arc::new(ConsumedStream {
            receiver: Arc::new(tokio::sync::Mutex::new(self.shared.consumed.subscribe())),
        })
    }
}

#[derive(Debug)]
struct NotificationsHandler {
    shared: Arc<Shared>,
}

#[derive(Debug)]
struct NotificationStream {
    receiver: Arc<tokio::sync::Mutex<broadcast::Receiver<ReceivedNotification>>>,
}

#[async_trait]
impl NotificationEventStream for NotificationStream {
    async fn next(&self) -> Result<ReceivedNotification, NotificationError> {
        self.receiver
            .lock()
            .await
            .recv()
            .await
            .map_err(|error| match error {
                broadcast::error::RecvError::Closed => NotificationError::Closed,
                broadcast::error::RecvError::Lagged(count) => NotificationError::Lagged { count },
            })
    }
}

#[derive(Debug)]
struct ActivationStream {
    receiver: Arc<tokio::sync::Mutex<broadcast::Receiver<ActivatedNotificationAction>>>,
}

#[async_trait]
impl NotificationActivationStream for ActivationStream {
    async fn next(&self) -> Result<ActivatedNotificationAction, NotificationError> {
        self.receiver
            .lock()
            .await
            .recv()
            .await
            .map_err(|error| match error {
                broadcast::error::RecvError::Closed => NotificationError::Closed,
                broadcast::error::RecvError::Lagged(count) => NotificationError::Lagged { count },
            })
    }
}

#[derive(Debug)]
struct ConsumedStream {
    receiver: Arc<tokio::sync::Mutex<broadcast::Receiver<ConsumedNotification>>>,
}

#[async_trait]
impl NotificationConsumedStream for ConsumedStream {
    async fn next(&self) -> Result<ConsumedNotification, NotificationError> {
        self.receiver
            .lock()
            .await
            .recv()
            .await
            .map_err(|error| match error {
                broadcast::error::RecvError::Closed => NotificationError::Closed,
                broadcast::error::RecvError::Lagged(count) => NotificationError::Lagged { count },
            })
    }
}

#[async_trait]
impl ChannelHandler for NotificationsHandler {
    async fn handle_frame(&self, source: String, payload: Vec<u8>) -> Result<(), ChannelError> {
        let frame = wire::NotificationFrame::decode(payload.as_slice())
            .map_err(|error| error.to_string())?;
        let body = frame
            .body
            .ok_or_else(|| "empty notification frame".to_owned())?;
        match body {
            wire::notification_frame::Body::Notification(wire) => {
                let host = self.shared.host().map_err(|error| error.to_string())?;
                let source_device = host
                    .device_manager()
                    .get(source.clone())
                    .map_err(|_| {
                        ChannelError::new(
                            mist_sdk::ChannelErrorCode::Rejected,
                            "notification source is not paired",
                        )
                    })?
                    .device;
                let decoded = decode_notification_with_images(wire, &self.shared.blobs)
                    .map_err(|error| error.clone())?;
                let notification = self
                    .download_images(&host, &source, decoded)
                    .await
                    .map_err(|error| error.clone())?;
                {
                    let mut tracking = self
                        .shared
                        .tracking
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    if tracking.received_notifications.len() >= MAX_TRACKED_NOTIFICATIONS * 4 {
                        tracking.received_notifications.clear();
                    }
                    tracking
                        .received_notifications
                        .insert((source.clone(), notification.id.clone()));
                }
                let _ = self.shared.notifications.send(ReceivedNotification {
                    source_endpoint_id: source,
                    source_device,
                    notification,
                });
            }
            wire::notification_frame::Body::ActionActivated(wire) => {
                self.shared.receive_activation(&source, wire)?;
            }
            wire::notification_frame::Body::Consumed(wire) => {
                self.shared.receive_consumed(&source, wire);
            }
        }
        Ok(())
    }
}

impl NotificationsHandler {
    async fn download_images(
        &self,
        host: &Arc<dyn Host>,
        source: &str,
        decoded: DecodedNotification,
    ) -> Result<Notification, String> {
        let DecodedNotification {
            mut notification,
            images,
        } = decoded;
        if host.device_manager().get(source.to_owned()).is_err() {
            return Err("notification source is not paired".to_owned());
        }
        let mut images = images.into_iter();
        for is_icon in [true, false] {
            let Some(metadata) = images.next() else {
                break;
            };
            let slot = if is_icon {
                &mut notification.app_icon
            } else {
                &mut notification.image
            };
            if slot.is_none() {
                continue;
            }
            if self
                .shared
                .blobs
                .download(source, &metadata.hash)
                .await
                .is_err()
            {
                *slot = None;
                continue;
            }
            let Ok(actual) = self.shared.blobs.blob_size(&metadata.hash).await else {
                *slot = None;
                continue;
            };
            if actual != metadata.size || actual > metadata.limit {
                *slot = None;
                continue;
            }
            let Ok(path) = self
                .shared
                .blobs
                .export(
                    &metadata.hash,
                    self.shared.download_directory.clone(),
                    &format!("{}.blob", metadata.hash),
                )
                .await
            else {
                *slot = None;
                continue;
            };
            if let Some(image) = slot.as_mut() {
                image.path = path.to_string_lossy().into_owned();
            }
        }
        Ok(notification)
    }
}

fn validate_mime_type(mime_type: &str) -> Result<(), &'static str> {
    if mime_type.is_empty()
        || mime_type.len() > 255
        || mime_type.trim() != mime_type
        || !mime_type.contains('/')
        || mime_type.chars().any(char::is_control)
    {
        return Err("invalid MIME type");
    }
    Ok(())
}

fn validate_notification(notification: &Notification) -> Result<(), String> {
    if notification.id.len() > 512 {
        return Err("notification id exceeds its protocol limit".to_owned());
    }
    if notification.application.chars().count() > 256 {
        return Err("notification application exceeds its protocol limit".to_owned());
    }
    if notification.title.chars().count() > 512 {
        return Err("notification title exceeds its protocol limit".to_owned());
    }
    if notification.body.chars().count() > 16 * 1024 {
        return Err("notification body exceeds its protocol limit".to_owned());
    }
    if notification.actions.len() > MAX_NOTIFICATION_ACTIONS {
        return Err("notification has too many actions".to_owned());
    }
    for action in &notification.actions {
        if action.id.is_empty() || action.id.len() > MAX_NOTIFICATION_ACTION_ID {
            return Err("notification action id exceeds its protocol limit".to_owned());
        }
        if action.label.chars().count() > MAX_NOTIFICATION_ACTION_LABEL {
            return Err("notification action label exceeds its protocol limit".to_owned());
        }
    }
    Ok(())
}

fn encode_notification(notification: &Notification) -> wire::Notification {
    wire::Notification {
        id: notification.id.clone(),
        application: notification.application.clone(),
        title: notification.title.clone(),
        body: notification.body.clone(),
        timestamp_ms: notification.timestamp_ms,
        silent: notification.silent,
        kind: match notification.kind {
            NotificationKind::Message => wire::NotificationKind::Message,
            NotificationKind::Media => wire::NotificationKind::Media,
            NotificationKind::Other => wire::NotificationKind::Other,
        }
        .into(),
        app_icon: None,
        image: None,
        actions: notification
            .actions
            .iter()
            .map(|action| wire::NotificationAction {
                id: action.id.clone(),
                label: action.label.clone(),
            })
            .collect(),
    }
}

struct DecodedNotification {
    notification: Notification,
    images: Vec<DecodedImage>,
}

struct DecodedImage {
    hash: String,
    size: u64,
    limit: u64,
}

fn decode_notification_image(
    image: &wire::NotificationImage,
    limit: u64,
    blobs: &Arc<dyn BlobService>,
) -> Result<DecodedImage, String> {
    validate_mime_type(&image.mime_type)?;
    if image.size == 0 {
        return Err("notification image is empty".to_owned());
    }
    if image.size > limit {
        return Err("notification image is too large".to_owned());
    }
    let ticket = blobs
        .inspect_ticket(&image.ticket)
        .map_err(|_| "notification image ticket is invalid".to_owned())?;
    let hash_bytes = blobs
        .hash_raw(&ticket.hash)
        .map_err(|_| "notification image ticket is invalid".to_owned())?;
    if ticket.recursive || hash_bytes != image.sha256 {
        return Err("notification image ticket is invalid".to_owned());
    }
    Ok(DecodedImage {
        hash: ticket.hash,
        size: image.size,
        limit,
    })
}

fn decode_notification_with_images(
    notification: wire::Notification,
    blobs: &Arc<dyn BlobService>,
) -> Result<DecodedNotification, String> {
    let mut images = Vec::new();
    if let Some(icon) = notification.app_icon.as_ref() {
        images.push(decode_notification_image(
            icon,
            MAX_NOTIFICATION_ICON_BYTES,
            blobs,
        )?);
    }
    if let Some(image) = notification.image.as_ref() {
        images.push(decode_notification_image(
            image,
            MAX_NOTIFICATION_IMAGE_BYTES,
            blobs,
        )?);
    }
    Ok(DecodedNotification {
        notification: decode_notification(notification)?,
        images,
    })
}

fn decode_notification(notification: wire::Notification) -> Result<Notification, String> {
    let result = Notification {
        id: notification.id,
        application: notification.application,
        title: notification.title,
        body: notification.body,
        timestamp_ms: notification.timestamp_ms,
        silent: notification.silent,
        kind: match wire::NotificationKind::try_from(notification.kind) {
            Ok(wire::NotificationKind::Message) => NotificationKind::Message,
            Ok(wire::NotificationKind::Media) => NotificationKind::Media,
            Ok(wire::NotificationKind::Other | wire::NotificationKind::Unspecified) | Err(_) => {
                NotificationKind::Other
            }
        },
        app_icon: notification
            .app_icon
            .as_ref()
            .map(|image| NotificationImage {
                mime_type: image.mime_type.clone(),
                path: String::new(),
            }),
        image: notification.image.as_ref().map(|image| NotificationImage {
            mime_type: image.mime_type.clone(),
            path: String::new(),
        }),
        actions: notification
            .actions
            .iter()
            .map(|action| NotificationAction {
                id: action.id.clone(),
                label: action.label.clone(),
            })
            .collect(),
    };
    validate_notification(&result)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mist_ext_blobs::{BlobError, BlobService, BlobTicketInfo, LeasedBlob, ReplicaNode};

    #[derive(Debug)]
    struct DummyBlobs;

    #[async_trait]
    impl BlobService for DummyBlobs {
        async fn import_file(&self, _path: PathBuf) -> Result<LeasedBlob, BlobError> {
            Err(BlobError::NotAttached)
        }

        async fn download(&self, _provider: &str, _hash: &str) -> Result<(), BlobError> {
            Err(BlobError::NotAttached)
        }

        async fn export(
            &self,
            _hash: &str,
            _directory: PathBuf,
            _file_name: &str,
        ) -> Result<PathBuf, BlobError> {
            Err(BlobError::NotAttached)
        }

        async fn export_unique(
            &self,
            _hash: &str,
            _directory: PathBuf,
            _file_name: &str,
        ) -> Result<PathBuf, BlobError> {
            Err(BlobError::NotAttached)
        }

        fn inspect_ticket(&self, _ticket: &str) -> Result<BlobTicketInfo, BlobError> {
            Err(BlobError::NotAttached)
        }

        fn hash_raw(&self, _hash: &str) -> Result<Vec<u8>, BlobError> {
            Err(BlobError::NotAttached)
        }

        async fn blob_size(&self, _hash: &str) -> Result<u64, BlobError> {
            Err(BlobError::NotAttached)
        }

        fn authorize(&self, _endpoint_id: &str, _hash: &str) {}

        fn release(&self, _lease_id: u64) {}

        fn ticket(&self, _hash: &str) -> Result<String, BlobError> {
            Err(BlobError::NotAttached)
        }

        async fn open_replica_node(
            &self,
            _endpoint: iroh::Endpoint,
            _docs_directory: Option<PathBuf>,
        ) -> Result<Arc<dyn ReplicaNode>, BlobError> {
            Err(BlobError::NotAttached)
        }

        async fn shutdown(&self) -> Result<(), BlobError> {
            Ok(())
        }
    }

    fn notification(actions: Vec<NotificationAction>) -> Notification {
        Notification {
            id: "n1".to_owned(),
            application: "App".to_owned(),
            title: "Title".to_owned(),
            body: "Body".to_owned(),
            timestamp_ms: 0,
            silent: false,
            kind: NotificationKind::Message,
            app_icon: None,
            image: None,
            actions,
        }
    }

    #[test]
    fn activation_requires_sender_to_be_a_recipient() {
        let shared = Shared::new(Arc::new(DummyBlobs), PathBuf::from("/tmp"));
        shared.remember_sent(&notification(vec![NotificationAction {
            id: "a1".to_owned(),
            label: "Open".to_owned(),
        }]));
        shared
            .tracking
            .lock()
            .unwrap()
            .notification_recipients
            .insert("n1".to_owned(), vec!["peer-a".to_owned()]);
        let activation = wire::NotificationActionActivated {
            notification_id: "n1".to_owned(),
            action_id: "a1".to_owned(),
        };
        let rejected = shared
            .receive_activation("peer-b", activation.clone())
            .unwrap_err();
        assert_eq!(rejected.code, mist_sdk::ChannelErrorCode::Rejected);
        shared.receive_activation("peer-a", activation).unwrap();
    }
}

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();
