//! `UniFFI` facade composing the Mist runtime with its default extensions.

use std::path::PathBuf;
use std::sync::Arc;

use mist_core::host::{MistFactory, MistRuntime};
use mist_ext_blobs::BlobsExtension;
use mist_ext_clipboard::{Clipboard, ClipboardExtension};
use mist_ext_files::{FileTransfer, FilesExtension};
use mist_ext_media::{Media, MediaCommandHandler, MediaExtension};
use mist_ext_notifications::{NotificationChannel, NotificationsExtension};
use mist_ext_vault::{VaultExtension, VaultResolver, Vaults};
use mist_sdk::{AppConfig, DeviceInfo, DeviceManager, Pairing, SecretStore};
use thiserror::Error;

/// Failure while constructing a composed Mist runtime.
#[cfg_attr(feature = "ffi", derive(uniffi::Error))]
#[derive(Debug, Error)]
pub enum StartupError {
    #[error("failed to run the Mist native executor: {reason}")]
    Executor { reason: String },
    #[error("failed to open Mist state: {reason}")]
    Storage { reason: String },
    #[error("failed to bind the Mist runtime: {reason}")]
    Bind { reason: String },
}

impl From<mist_core::host::StartupError> for StartupError {
    fn from(error: mist_core::host::StartupError) -> Self {
        match error {
            mist_core::host::StartupError::Executor { reason } => Self::Executor { reason },
            mist_core::host::StartupError::Storage { reason } => Self::Storage { reason },
            mist_core::host::StartupError::Bind { reason } => Self::Bind { reason },
        }
    }
}

/// Composed Mist runtime with every default extension attached.
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistConnect {
    runtime: Arc<MistRuntime>,
    notifications: Arc<dyn NotificationChannel>,
    clipboard: Arc<dyn Clipboard>,
    media: Arc<dyn Media>,
    files: Arc<dyn FileTransfer>,
    vaults: Arc<dyn Vaults>,
    resolver: Arc<dyn VaultResolver>,
    _blobs_ext: Arc<BlobsExtension>,
    _notifications_ext: Arc<NotificationsExtension>,
    _clipboard_ext: Arc<ClipboardExtension>,
    _files_ext: Arc<FilesExtension>,
    _media_ext: Arc<MediaExtension>,
    _vault_ext: Arc<VaultExtension>,
}

impl std::fmt::Debug for MistConnect {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MistConnect")
            .field("endpoint_id", &self.runtime.endpoint_id())
            .finish_non_exhaustive()
    }
}

#[cfg_attr(feature = "ffi", uniffi::export(async_runtime = "tokio"))]
impl MistConnect {
    /// Returns the stable local Iroh endpoint identity.
    #[must_use]
    pub fn endpoint_id(&self) -> String {
        self.runtime.endpoint_id()
    }

    /// Returns the paired-device management service.
    #[must_use]
    pub fn device_manager(&self) -> Arc<dyn DeviceManager> {
        self.runtime.device_manager()
    }

    /// Returns the pairing service.
    #[must_use]
    pub fn pairing(&self) -> Arc<dyn Pairing> {
        self.runtime.pairing()
    }

    /// Returns the notification channel.
    #[must_use]
    pub fn notification_channel(&self) -> Arc<dyn NotificationChannel> {
        Arc::clone(&self.notifications)
    }

    /// Returns the clipboard service.
    #[must_use]
    pub fn clipboard(&self) -> Arc<dyn Clipboard> {
        Arc::clone(&self.clipboard)
    }

    /// Returns the media player service.
    #[must_use]
    pub fn media(&self) -> Arc<dyn Media> {
        Arc::clone(&self.media)
    }

    /// Returns the file transfer service.
    #[must_use]
    pub fn files(&self) -> Arc<dyn FileTransfer> {
        Arc::clone(&self.files)
    }

    /// Returns the encrypted vault service.
    #[must_use]
    pub fn vaults(&self) -> Arc<dyn Vaults> {
        Arc::clone(&self.vaults)
    }

    /// Returns the local vault directory resolver.
    #[must_use]
    pub fn vault_resolver(&self) -> Arc<dyn VaultResolver> {
        Arc::clone(&self.resolver)
    }

    /// Closes active sessions and the local endpoint.
    pub async fn shutdown(&self) {
        self.runtime.shutdown().await;
    }
}

async fn compose(
    storage: &std::path::Path,
    factory: MistFactory,
    handler: Option<Arc<dyn MediaCommandHandler>>,
) -> Result<Arc<MistConnect>, StartupError> {
    let blobs_ext = BlobsExtension::new(storage.join("blobs"));
    let blobs = blobs_ext.service();
    let notifications_ext =
        NotificationsExtension::new(Arc::clone(&blobs), storage.join("notifications"));
    let clipboard_ext = ClipboardExtension::new(Arc::clone(&blobs), storage.join("clipboard"));
    let files_ext = FilesExtension::new(Arc::clone(&blobs), None);
    let media_ext = MediaExtension::new(Arc::clone(&blobs));
    let vault_ext = VaultExtension::new(Arc::clone(&blobs), storage.join("docs"));
    let notifications = notifications_ext.channel();
    let clipboard = clipboard_ext.clipboard();
    let files = files_ext.files();
    let media = media_ext.media();
    let vaults = vault_ext.vaults();
    let resolver = vault_ext.resolver();
    if let Some(handler) = handler {
        media_ext.set_media_command_handler(handler);
    }
    let factory = factory
        .extension(Arc::clone(&blobs_ext) as Arc<dyn mist_sdk::Extension>)
        .extension(Arc::clone(&notifications_ext) as Arc<dyn mist_sdk::Extension>)
        .extension(Arc::clone(&clipboard_ext) as Arc<dyn mist_sdk::Extension>)
        .extension(Arc::clone(&files_ext) as Arc<dyn mist_sdk::Extension>)
        .extension(Arc::clone(&media_ext) as Arc<dyn mist_sdk::Extension>)
        .extension(Arc::clone(&vault_ext) as Arc<dyn mist_sdk::Extension>);
    let runtime = factory.create().await?;
    Ok(Arc::new(MistConnect {
        runtime,
        notifications,
        clipboard,
        media,
        files,
        vaults,
        resolver,
        _blobs_ext: blobs_ext,
        _notifications_ext: notifications_ext,
        _clipboard_ext: clipboard_ext,
        _files_ext: files_ext,
        _media_ext: media_ext,
        _vault_ext: vault_ext,
    }))
}

/// Creates the default composed runtime.
///
/// # Errors
///
/// Returns an error when the native executor, persistent state, or Iroh
/// endpoint cannot initialize.
#[cfg_attr(feature = "ffi", uniffi::export(async_runtime = "tokio"))]
pub async fn create_mist_connect(
    config: AppConfig,
    device_info: DeviceInfo,
) -> Result<Arc<MistConnect>, StartupError> {
    let storage = PathBuf::from(&config.state_directory);
    let factory = MistFactory::new(config, device_info)?;
    compose(&storage, factory, None).await
}

/// Creates the composed runtime with a media command handler and an
/// embedder-supplied primary secret store (for example Android Keystore),
/// falling back to the `SQLite` secrets table.
///
/// # Errors
///
/// Returns an error when the native executor, persistent state, or Iroh
/// endpoint cannot initialize.
#[cfg_attr(feature = "ffi", uniffi::export(async_runtime = "tokio"))]
pub async fn create_mist_connect_with_media_and_secrets(
    config: AppConfig,
    device_info: DeviceInfo,
    handler: Box<dyn MediaCommandHandler>,
    secret_store: Box<dyn SecretStore>,
) -> Result<Arc<MistConnect>, StartupError> {
    let storage = PathBuf::from(&config.state_directory);
    let factory =
        MistFactory::new(config, device_info)?.secrets_with_fallback(Arc::from(secret_store));
    compose(&storage, factory, Some(Arc::from(handler))).await
}

/// Creates the composed runtime with an embedder-supplied primary secret
/// store (for example Android Keystore), falling back to `SQLite`.
///
/// # Errors
///
/// Returns an error when the native executor, persistent state, or Iroh
/// endpoint cannot initialize.
#[cfg_attr(feature = "ffi", uniffi::export(async_runtime = "tokio"))]
pub async fn create_mist_connect_with_secrets(
    config: AppConfig,
    device_info: DeviceInfo,
    secret_store: Box<dyn SecretStore>,
) -> Result<Arc<MistConnect>, StartupError> {
    let storage = PathBuf::from(&config.state_directory);
    let factory =
        MistFactory::new(config, device_info)?.secrets_with_fallback(Arc::from(secret_store));
    compose(&storage, factory, None).await
}

/// Creates the composed runtime with a media command handler attached.
///
/// # Errors
///
/// Returns an error when the native executor, persistent state, or Iroh
/// endpoint cannot initialize.
#[cfg_attr(feature = "ffi", uniffi::export(async_runtime = "tokio"))]
pub async fn create_mist_connect_with_media(
    config: AppConfig,
    device_info: DeviceInfo,
    handler: Box<dyn MediaCommandHandler>,
) -> Result<Arc<MistConnect>, StartupError> {
    let storage = PathBuf::from(&config.state_directory);
    let factory = MistFactory::new(config, device_info)?;
    compose(&storage, factory, Some(Arc::from(handler))).await
}

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();
