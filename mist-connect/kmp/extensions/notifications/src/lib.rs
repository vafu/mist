#![allow(clippy::missing_errors_doc, clippy::needless_pass_by_value)]
//! Optional KMP wrapper for the Mist notifications extension.

use std::path::PathBuf;
use std::sync::Arc;

use mist_ext_notifications::{
    ActivatedNotificationAction, ConsumedNotification, Notification, NotificationActivationStream,
    NotificationChannel, NotificationConsumedStream, NotificationError, NotificationEventStream,
    NotificationsExtension, ReceivedNotification,
};
use mist_kmp_core::{MistKmpRuntime, StartupError, spawn_on};
use mist_kmp_ext_blobs::MistBlobs;
use tokio::runtime::Handle;

/// Attaches the notifications extension and returns its channel handle.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn attach_notifications(
    runtime: Arc<MistKmpRuntime>,
    blobs: Arc<MistBlobs>,
    download_directory: String,
) -> Result<Arc<MistNotifications>, StartupError> {
    let extension = NotificationsExtension::new(blobs.service(), PathBuf::from(download_directory));
    let channel = extension.channel();
    let handle = runtime.tokio_handle();
    runtime.attach_extension(extension)?;
    Ok(Arc::new(MistNotifications {
        handle,
        inner: channel,
    }))
}

#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistNotifications {
    handle: Handle,
    inner: Arc<dyn NotificationChannel>,
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistNotifications {
    pub async fn push(
        &self,
        notification: Notification,
        targets: Vec<String>,
    ) -> Result<(), NotificationError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move {
            inner.push(notification, targets).await
        })
        .await
        {
            Ok(result) => result,
            Err(reason) => Err(NotificationError::Executor { reason }),
        }
    }

    #[must_use]
    pub fn subscribe(&self) -> Arc<MistNotificationEvents> {
        Arc::new(MistNotificationEvents {
            handle: self.handle.clone(),
            inner: self.inner.subscribe(),
        })
    }

    pub async fn activate(
        &self,
        source_endpoint_id: String,
        notification_id: String,
        action_id: String,
    ) -> Result<(), NotificationError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move {
            inner
                .activate(source_endpoint_id, notification_id, action_id)
                .await
        })
        .await
        {
            Ok(result) => result,
            Err(reason) => Err(NotificationError::Executor { reason }),
        }
    }

    pub async fn consume(
        &self,
        source_endpoint_id: String,
        notification_id: String,
    ) -> Result<(), NotificationError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move {
            inner.consume(source_endpoint_id, notification_id).await
        })
        .await
        {
            Ok(result) => result,
            Err(reason) => Err(NotificationError::Executor { reason }),
        }
    }

    pub async fn retract(&self, notification_id: String) -> Result<(), NotificationError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(
            &self.handle,
            async move { inner.retract(notification_id).await },
        )
        .await
        {
            Ok(result) => result,
            Err(reason) => Err(NotificationError::Executor { reason }),
        }
    }

    #[must_use]
    pub fn subscribe_activations(&self) -> Arc<MistNotificationActivations> {
        Arc::new(MistNotificationActivations {
            handle: self.handle.clone(),
            inner: self.inner.subscribe_activations(),
        })
    }

    #[must_use]
    pub fn subscribe_consumed(&self) -> Arc<MistNotificationConsumed> {
        Arc::new(MistNotificationConsumed {
            handle: self.handle.clone(),
            inner: self.inner.subscribe_consumed(),
        })
    }
}

#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistNotificationEvents {
    handle: Handle,
    inner: Arc<dyn NotificationEventStream>,
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistNotificationEvents {
    pub async fn next(&self) -> Result<ReceivedNotification, NotificationError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move { inner.next().await }).await {
            Ok(result) => result,
            Err(reason) => Err(NotificationError::Executor { reason }),
        }
    }
}

#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistNotificationActivations {
    handle: Handle,
    inner: Arc<dyn NotificationActivationStream>,
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistNotificationActivations {
    pub async fn next(&self) -> Result<ActivatedNotificationAction, NotificationError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move { inner.next().await }).await {
            Ok(result) => result,
            Err(reason) => Err(NotificationError::Executor { reason }),
        }
    }
}

#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistNotificationConsumed {
    handle: Handle,
    inner: Arc<dyn NotificationConsumedStream>,
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistNotificationConsumed {
    pub async fn next(&self) -> Result<ConsumedNotification, NotificationError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move { inner.next().await }).await {
            Ok(result) => result,
            Err(reason) => Err(NotificationError::Executor { reason }),
        }
    }
}

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();
