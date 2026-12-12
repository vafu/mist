use std::fmt::Debug;
use std::sync::Arc;

use async_trait::async_trait;
use thiserror::Error;

use crate::DeviceInfo;

/// What a platform notification represents.
///
/// The originating platform classifies the notification; the shared runtime
/// decides which feature consumes it. Media transport updates are dropped by
/// the generic notification feature and belong to the media feature instead.
#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum NotificationKind {
    /// Interactive content such as messages, alerts, and reminders.
    Message,
    /// Media playback transport state, including track and playback controls.
    Media,
    /// Any other notification the platform could not classify.
    Other,
}

/// An image attached to a notification.
///
/// `path` is an absolute path to a regular file the caller owns. Runtimes copy
/// or stream it; the path never identifies a peer-address or network resource.
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct NotificationImage {
    pub mime_type: String,
    pub path: String,
}

/// One actionable button attached to a notification.
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct NotificationAction {
    /// Stable action key, unique within its notification.
    pub id: String,
    /// User-visible button label.
    pub label: String,
}

/// Platform-neutral notification exchanged between Mist devices.
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct Notification {
    pub id: String,
    pub application: String,
    pub title: String,
    pub body: String,
    pub timestamp_ms: i64,
    pub silent: bool,
    pub kind: NotificationKind,
    /// Small application icon, typically 48-96 px.
    pub app_icon: Option<NotificationImage>,
    /// Larger content image such as a photo or album art.
    pub image: Option<NotificationImage>,
    /// Actionable buttons. Empty when the notification has no actions.
    pub actions: Vec<NotificationAction>,
}

/// Notification received from an authenticated peer.
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct ReceivedNotification {
    pub source_endpoint_id: String,
    pub source_device: DeviceInfo,
    pub notification: Notification,
}

/// An action the user activated on a remote notification.
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct ActivatedNotificationAction {
    /// Endpoint that originally sent the notification.
    pub source_endpoint_id: String,
    /// Identifier of the notification the action belongs to.
    pub notification_id: String,
    /// Identifier of the activated action.
    pub action_id: String,
}

/// A notification this device sent which the receiving peer is now done with.
///
/// The peer either dismissed the notification or activated an action that
/// consumed it. The owning device clears its local copy.
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct ConsumedNotification {
    /// Endpoint that consumed the notification.
    pub source_endpoint_id: String,
    /// Identifier of the consumed notification.
    pub notification_id: String,
}

/// Failure while sending or receiving notifications.
#[derive(Debug, Error, uniffi::Error)]
pub enum NotificationError {
    #[error("invalid endpoint ID: {reason}")]
    InvalidEndpointId { reason: String },
    #[error("unknown paired device {endpoint_id}")]
    UnknownDevice { endpoint_id: String },
    #[error("no device is selected")]
    NoSelectedDevices,
    #[error("notifications are not available for {endpoint_id}")]
    IneligibleTarget { endpoint_id: String },
    #[error("notifications are disabled")]
    FeatureDisabled,
    #[error("device {endpoint_id} is disconnected")]
    Disconnected { endpoint_id: String },
    #[error("notification transport failed: {reason}")]
    Transport { reason: String },
    #[error("the Mist notification stream is closed")]
    Closed,
    #[error("notification subscriber missed {count} events")]
    Lagged { count: u64 },
    #[error("failed to run notification work on the Mist native executor: {reason}")]
    Executor { reason: String },
    #[error("notification {notification_id} is no longer available")]
    UnknownNotification { notification_id: String },
    #[error("action {action_id} is not available on notification {notification_id}")]
    UnknownAction {
        notification_id: String,
        action_id: String,
    },
}

/// Event-driven stream of remote notifications.
#[uniffi::export]
#[async_trait]
pub trait NotificationEventStream: Send + Sync + Debug {
    async fn next(&self) -> Result<ReceivedNotification, NotificationError>;
}

/// Sends notifications and creates reactive receive streams.
#[uniffi::export]
#[async_trait]
pub trait NotificationChannel: Send + Sync + Debug {
    async fn push(
        &self,
        notification: Notification,
        targets: Vec<String>,
    ) -> Result<(), NotificationError>;

    fn subscribe(&self) -> Arc<dyn NotificationEventStream>;

    /// Activates an action on a notification that originated on `source_endpoint_id`.
    ///
    /// The owning device performs the action; this returns once it was delivered,
    /// not once the remote app has finished handling it.
    ///
    /// # Errors
    ///
    /// Returns an error when the action is unknown or the device is unreachable.
    async fn activate(
        &self,
        source_endpoint_id: String,
        notification_id: String,
        action_id: String,
    ) -> Result<(), NotificationError>;

    /// Reports that a notification this device received is now consumed.
    ///
    /// Called when the user dismisses a remote notification, or when an
    /// activated action consumed it. `source_endpoint_id` identifies the device
    /// that sent the notification. When the notification has not been delivered
    /// yet, the pending copy is dropped instead.
    ///
    /// # Errors
    ///
    /// Returns an error when the device is unknown or unreachable.
    async fn consume(
        &self,
        source_endpoint_id: String,
        notification_id: String,
    ) -> Result<(), NotificationError>;

    /// Retracts a notification this device sent from every peer that has it.
    ///
    /// Called when the local copy is dismissed. Pending copies are dropped
    /// before delivery; delivered ones are removed on the peers.
    ///
    /// # Errors
    ///
    /// Transport failures are reported but do not prevent retraction.
    async fn retract(&self, notification_id: String) -> Result<(), NotificationError>;

    /// Creates a stream of actions activated on notifications this device sent.
    fn subscribe_activations(&self) -> Arc<dyn NotificationActivationStream>;

    /// Creates a stream of notifications this device sent that peers consumed.
    fn subscribe_consumed(&self) -> Arc<dyn NotificationConsumedStream>;
}

/// Event-driven stream of actions activated on notifications this device sent.
#[uniffi::export]
#[async_trait]
pub trait NotificationActivationStream: Send + Sync + Debug {
    /// Suspends until the next activated action is available.
    async fn next(&self) -> Result<ActivatedNotificationAction, NotificationError>;
}

/// Event-driven stream of notifications this device sent that peers consumed.
#[uniffi::export]
#[async_trait]
pub trait NotificationConsumedStream: Send + Sync + Debug {
    /// Suspends until the next consumed notification is available.
    async fn next(&self) -> Result<ConsumedNotification, NotificationError>;
}
