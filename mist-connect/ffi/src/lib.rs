#![allow(clippy::missing_errors_doc)]
//! `UniFFI` facade composing the Mist runtime with its extensions.
//!
//! Each [`MistConnect`] owns its own Tokio runtime. Constructors, getters, and
//! shutdown are synchronous blocking calls over that runtime; network/service
//! operations that need async remain `suspend` and execute on the owned runtime
//! handle before awaiting their join handle. FFI consumers select built-in
//! plugins and configure hooks through [`MistConnectOptions`] plus the optional
//! media-handler and secret-store arguments. Arbitrary custom extensions are a
//! Rust facade/bundle feature, not a `UniFFI` callback.

use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use mist::{MistRuntime, ShutdownError, StartupError};
use mist_bundle::{BundleOptions, MistBundle, PluginSelection, Services};
use mist_sdk::{AppConfig, DeviceInfo, DeviceManager, Pairing, SecretStore};
use tokio::runtime::{Builder, Handle, Runtime};

#[cfg(feature = "clipboard")]
use mist_ext_clipboard::{Clipboard, ClipboardContent, ClipboardError, ClipboardEventStream};
#[cfg(feature = "files")]
use mist_ext_files::{
    FileInboxStream, FileOffer, FileOfferStream, FileShare, FileTransfer, ReceivedFile,
    TransferError,
};
#[cfg(feature = "media")]
use mist_ext_media::{
    Media, MediaCommand, MediaCommandHandler, MediaError, MediaEvent, MediaEventStream, MediaPlayer,
};
#[cfg(feature = "notifications")]
use mist_ext_notifications::{
    ActivatedNotificationAction, ConsumedNotification, Notification, NotificationActivationStream,
    NotificationChannel, NotificationConsumedStream, NotificationError, NotificationEventStream,
    ReceivedNotification,
};
#[cfg(feature = "vaults")]
use mist_ext_vault::{Vault, VaultAccess, VaultError, VaultMember, VaultResolver, Vaults};

/// Built-in extension selectable when composing an FFI runtime.
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Plugin {
    Blobs,
    Notifications,
    Clipboard,
    Files,
    Media,
    Vaults,
}

/// Composition options for [`create_mist_connect_with_options`].
///
/// An empty `plugins` list composes the minimal core runtime (endpoint,
/// devices, pairing, channels) without feature extensions.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Debug, Default)]
pub struct MistConnectOptions {
    pub plugins: Vec<Plugin>,
    /// Optional directory for accepted incoming files.
    pub files_inbox: Option<String>,
    /// Use the platform OS keystore under `AppConfig.secret_namespace`.
    pub platform_secrets: bool,
}

impl MistConnectOptions {
    fn into_bundle_options(self) -> BundleOptions {
        let mut selection = PluginSelection::none();
        for plugin in self.plugins {
            match plugin {
                Plugin::Blobs => selection.blobs = true,
                Plugin::Notifications => selection.notifications = true,
                Plugin::Clipboard => selection.clipboard = true,
                Plugin::Files => selection.files = true,
                Plugin::Media => selection.media = true,
                Plugin::Vaults => selection.vaults = true,
            }
        }
        BundleOptions {
            plugins: selection,
            files_inbox: self.files_inbox.map(PathBuf::from),
            platform_secrets: self.platform_secrets,
            ..BundleOptions::default()
        }
    }
}

fn available_plugins() -> Vec<Plugin> {
    let mut plugins = Vec::new();
    if cfg!(feature = "blobs") {
        plugins.push(Plugin::Blobs);
    }
    if cfg!(feature = "notifications") {
        plugins.push(Plugin::Notifications);
    }
    if cfg!(feature = "clipboard") {
        plugins.push(Plugin::Clipboard);
    }
    if cfg!(feature = "files") {
        plugins.push(Plugin::Files);
    }
    if cfg!(feature = "media") {
        plugins.push(Plugin::Media);
    }
    if cfg!(feature = "vaults") {
        plugins.push(Plugin::Vaults);
    }
    plugins
}

async fn spawn_on<T, F>(handle: &Handle, future: F) -> Result<T, String>
where
    T: Send + 'static,
    F: Future<Output = T> + Send + 'static,
{
    handle
        .spawn(future)
        .await
        .map_err(|error| format!("Mist runtime task failed: {error}"))
}

/// Composed Mist runtime with its own Tokio runtime and selected services.
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistConnect {
    runtime: Arc<MistRuntime>,
    tokio_runtime: Runtime,
    handle: Handle,
    #[allow(dead_code)]
    services: Services,
}

impl std::fmt::Debug for MistConnect {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MistConnect")
            .field("endpoint_id", &self.runtime.endpoint_id())
            .finish_non_exhaustive()
    }
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistConnect {
    /// Returns the stable local Iroh endpoint identity.
    #[must_use]
    pub fn endpoint_id(&self) -> String {
        self.runtime.endpoint_id()
    }

    /// Returns the paired-device management service.
    #[must_use]
    pub fn device_manager(&self) -> Arc<MistDevices> {
        Arc::new(MistDevices {
            handle: self.handle.clone(),
            inner: self.runtime.device_manager(),
        })
    }

    /// Returns the pairing service.
    #[must_use]
    pub fn pairing(&self) -> Arc<MistPairing> {
        Arc::new(MistPairing {
            handle: self.handle.clone(),
            inner: self.runtime.pairing(),
        })
    }

    /// Closes active sessions and the local endpoint.
    ///
    /// # Errors
    ///
    /// Returns an error when an attached extension fails to shut down.
    pub fn shutdown(&self) -> Result<(), ShutdownError> {
        self.tokio_runtime.block_on(self.runtime.shutdown())
    }
}

#[cfg(feature = "notifications")]
#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistConnect {
    /// Returns the notification channel when the notifications plugin is
    /// compiled in and attached.
    #[must_use]
    pub fn notification_channel(&self) -> Option<Arc<MistNotifications>> {
        self.services.notifications.clone().map(|inner| {
            Arc::new(MistNotifications {
                handle: self.handle.clone(),
                inner,
            })
        })
    }
}

#[cfg(feature = "clipboard")]
#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistConnect {
    /// Returns the clipboard service when compiled in and attached.
    #[must_use]
    pub fn clipboard(&self) -> Option<Arc<MistClipboard>> {
        self.services.clipboard.clone().map(|inner| {
            Arc::new(MistClipboard {
                handle: self.handle.clone(),
                inner,
            })
        })
    }
}

#[cfg(feature = "media")]
#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistConnect {
    /// Returns the media service when compiled in and attached.
    #[must_use]
    pub fn media(&self) -> Option<Arc<MistMedia>> {
        self.services.media.clone().map(|inner| {
            Arc::new(MistMedia {
                handle: self.handle.clone(),
                inner,
            })
        })
    }
}

#[cfg(feature = "files")]
#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistConnect {
    /// Returns the files service when compiled in and attached.
    #[must_use]
    pub fn files(&self) -> Option<Arc<MistFiles>> {
        self.services.files.clone().map(|inner| {
            Arc::new(MistFiles {
                handle: self.handle.clone(),
                inner,
            })
        })
    }
}

#[cfg(feature = "vaults")]
#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistConnect {
    /// Returns the vault service when compiled in and attached.
    #[must_use]
    pub fn vaults(&self) -> Option<Arc<MistVaults>> {
        self.services.vaults.clone().map(|inner| {
            Arc::new(MistVaults {
                handle: self.handle.clone(),
                inner,
            })
        })
    }

    /// Returns the vault resolver when compiled in and attached.
    #[must_use]
    pub fn vault_resolver(&self) -> Option<Arc<MistVaultResolver>> {
        self.services.vault_resolver.clone().map(|inner| {
            Arc::new(MistVaultResolver {
                handle: self.handle.clone(),
                inner,
            })
        })
    }
}

// ---------------------------------------------------------------------------
// Device and pairing wrappers
// ---------------------------------------------------------------------------

#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistDevices {
    handle: Handle,
    inner: Arc<dyn DeviceManager>,
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistDevices {
    #[must_use]
    pub fn list(&self) -> Vec<mist_sdk::ManagedDevice> {
        self.inner.list()
    }

    pub fn get(
        &self,
        endpoint_id: String,
    ) -> Result<mist_sdk::ManagedDevice, mist_sdk::DeviceError> {
        self.inner.get(endpoint_id)
    }

    #[must_use]
    pub fn subscribe(&self) -> Arc<MistDeviceEvents> {
        Arc::new(MistDeviceEvents {
            handle: self.handle.clone(),
            inner: self.inner.subscribe(),
        })
    }

    pub fn select(&self, endpoint_id: String, selected: bool) -> Result<(), mist_sdk::DeviceError> {
        self.inner.select(endpoint_id, selected)
    }

    pub async fn connect(&self, endpoint_id: String) -> Result<(), mist_sdk::DeviceError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(
            &self.handle,
            async move { inner.connect(endpoint_id).await },
        )
        .await
        {
            Ok(result) => result,
            Err(reason) => Err(mist_sdk::DeviceError::Executor { reason }),
        }
    }

    pub fn disconnect(&self, endpoint_id: String) -> Result<(), mist_sdk::DeviceError> {
        self.inner.disconnect(endpoint_id)
    }

    pub fn forget(&self, endpoint_id: String) -> Result<(), mist_sdk::DeviceError> {
        self.inner.forget(endpoint_id)
    }
}

#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistDeviceEvents {
    handle: Handle,
    inner: Arc<dyn mist_sdk::DeviceEventStream>,
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistDeviceEvents {
    pub async fn next(&self) -> Result<mist_sdk::DeviceEvent, mist_sdk::DeviceEventError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move { inner.next().await }).await {
            Ok(result) => result,
            Err(reason) => Err(mist_sdk::DeviceEventError::Executor { reason }),
        }
    }
}

#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistPairing {
    handle: Handle,
    inner: Arc<dyn Pairing>,
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistPairing {
    pub fn initiate(&self) -> Result<mist_sdk::PairingOffer, mist_sdk::PairingError> {
        self.inner.initiate()
    }

    pub fn cancel(&self) {
        self.inner.cancel();
    }

    pub async fn accept(
        &self,
        offer: mist_sdk::PairingOffer,
    ) -> Result<mist_sdk::PairedPeer, mist_sdk::PairingError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move { inner.accept(offer).await }).await {
            Ok(result) => result,
            Err(reason) => Err(mist_sdk::PairingError::Executor { reason }),
        }
    }

    pub async fn wait_for_peer(&self) -> Result<mist_sdk::PairedPeer, mist_sdk::PairingError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move { inner.wait_for_peer().await }).await {
            Ok(result) => result,
            Err(reason) => Err(mist_sdk::PairingError::Executor { reason }),
        }
    }
}

// ---------------------------------------------------------------------------
// Notifications wrappers
// ---------------------------------------------------------------------------

#[cfg(feature = "notifications")]
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistNotifications {
    handle: Handle,
    inner: Arc<dyn NotificationChannel>,
}

#[cfg(feature = "notifications")]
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

#[cfg(feature = "notifications")]
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistNotificationEvents {
    handle: Handle,
    inner: Arc<dyn NotificationEventStream>,
}

#[cfg(feature = "notifications")]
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

#[cfg(feature = "notifications")]
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistNotificationActivations {
    handle: Handle,
    inner: Arc<dyn NotificationActivationStream>,
}

#[cfg(feature = "notifications")]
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

#[cfg(feature = "notifications")]
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistNotificationConsumed {
    handle: Handle,
    inner: Arc<dyn NotificationConsumedStream>,
}

#[cfg(feature = "notifications")]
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

// ---------------------------------------------------------------------------
// Clipboard wrappers
// ---------------------------------------------------------------------------

#[cfg(feature = "clipboard")]
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistClipboard {
    handle: Handle,
    inner: Arc<dyn Clipboard>,
}

#[cfg(feature = "clipboard")]
#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistClipboard {
    pub async fn push(
        &self,
        content: ClipboardContent,
        targets: Vec<String>,
    ) -> Result<(), ClipboardError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(
            &self.handle,
            async move { inner.push(content, targets).await },
        )
        .await
        {
            Ok(result) => result,
            Err(reason) => Err(ClipboardError::Executor { reason }),
        }
    }

    #[must_use]
    pub fn subscribe(&self) -> Arc<MistClipboardEvents> {
        Arc::new(MistClipboardEvents {
            handle: self.handle.clone(),
            inner: self.inner.subscribe(),
        })
    }
}

#[cfg(feature = "clipboard")]
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistClipboardEvents {
    handle: Handle,
    inner: Arc<dyn ClipboardEventStream>,
}

#[cfg(feature = "clipboard")]
#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistClipboardEvents {
    pub async fn next(&self) -> Result<mist_ext_clipboard::ReceivedClipboard, ClipboardError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move { inner.next().await }).await {
            Ok(result) => result,
            Err(reason) => Err(ClipboardError::Executor { reason }),
        }
    }
}

// ---------------------------------------------------------------------------
// Files wrappers
// ---------------------------------------------------------------------------

#[cfg(feature = "files")]
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistFiles {
    handle: Handle,
    inner: Arc<dyn FileTransfer>,
}

#[cfg(feature = "files")]
#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistFiles {
    pub async fn share(
        &self,
        path: String,
        targets: Vec<String>,
    ) -> Result<FileShare, TransferError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(
            &self.handle,
            async move { inner.share(path, targets).await },
        )
        .await
        {
            Ok(result) => result,
            Err(reason) => Err(TransferError::Executor { reason }),
        }
    }

    #[must_use]
    pub fn subscribe(&self) -> Arc<MistFileOffers> {
        Arc::new(MistFileOffers {
            handle: self.handle.clone(),
            inner: self.inner.subscribe(),
        })
    }

    pub async fn accept(&self, offer: FileOffer) -> Result<String, TransferError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move { inner.accept(offer).await }).await {
            Ok(result) => result,
            Err(reason) => Err(TransferError::Executor { reason }),
        }
    }

    #[must_use]
    pub fn subscribe_inbox(&self) -> Arc<MistFileInbox> {
        Arc::new(MistFileInbox {
            handle: self.handle.clone(),
            inner: self.inner.subscribe_inbox(),
        })
    }
}

#[cfg(feature = "files")]
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistFileOffers {
    handle: Handle,
    inner: Arc<dyn FileOfferStream>,
}

#[cfg(feature = "files")]
#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistFileOffers {
    pub async fn next(&self) -> Result<FileOffer, TransferError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move { inner.next().await }).await {
            Ok(result) => result,
            Err(reason) => Err(TransferError::Executor { reason }),
        }
    }
}

#[cfg(feature = "files")]
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistFileInbox {
    handle: Handle,
    inner: Arc<dyn FileInboxStream>,
}

#[cfg(feature = "files")]
#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistFileInbox {
    pub async fn next(&self) -> Result<ReceivedFile, TransferError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move { inner.next().await }).await {
            Ok(result) => result,
            Err(reason) => Err(TransferError::Executor { reason }),
        }
    }
}

// ---------------------------------------------------------------------------
// Media wrappers
// ---------------------------------------------------------------------------

#[cfg(feature = "media")]
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistMedia {
    handle: Handle,
    inner: Arc<dyn Media>,
}

#[cfg(feature = "media")]
#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistMedia {
    #[must_use]
    pub fn list(&self) -> Vec<MediaPlayer> {
        self.inner.list()
    }

    #[must_use]
    pub fn subscribe(&self) -> Arc<MistMediaEvents> {
        Arc::new(MistMediaEvents {
            handle: self.handle.clone(),
            inner: self.inner.subscribe(),
        })
    }

    pub async fn command(
        &self,
        player_id: String,
        command: MediaCommand,
    ) -> Result<(), MediaError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move {
            inner.command(player_id, command).await
        })
        .await
        {
            Ok(result) => result,
            Err(reason) => Err(MediaError::Executor { reason }),
        }
    }

    pub fn publish_local(&self, players: Vec<MediaPlayer>) -> Result<(), MediaError> {
        self.inner.publish_local(players)
    }
}

#[cfg(feature = "media")]
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistMediaEvents {
    handle: Handle,
    inner: Arc<dyn MediaEventStream>,
}

#[cfg(feature = "media")]
#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistMediaEvents {
    pub async fn next(&self) -> Result<MediaEvent, MediaError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move { inner.next().await }).await {
            Ok(result) => result,
            Err(reason) => Err(MediaError::Executor { reason }),
        }
    }
}

// ---------------------------------------------------------------------------
// Vault wrappers
// ---------------------------------------------------------------------------

#[cfg(feature = "vaults")]
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistVaults {
    handle: Handle,
    inner: Arc<dyn Vaults>,
}

#[cfg(feature = "vaults")]
#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistVaults {
    pub async fn create(&self, name: String, path: String) -> Result<Vault, VaultError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move { inner.create(name, path).await }).await {
            Ok(result) => result,
            Err(reason) => Err(VaultError::Executor { reason }),
        }
    }

    pub fn list(&self) -> Result<Vec<Vault>, VaultError> {
        self.inner.list()
    }

    pub fn members(&self, vault_id: String) -> Result<Vec<VaultMember>, VaultError> {
        self.inner.members(vault_id)
    }

    pub async fn grant(
        &self,
        vault_id: String,
        endpoint_id: String,
        access: VaultAccess,
    ) -> Result<VaultMember, VaultError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move {
            inner.grant(vault_id, endpoint_id, access).await
        })
        .await
        {
            Ok(result) => result,
            Err(reason) => Err(VaultError::Executor { reason }),
        }
    }
}

#[cfg(feature = "vaults")]
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistVaultResolver {
    #[allow(dead_code)]
    handle: Handle,
    inner: Arc<dyn VaultResolver>,
}

#[cfg(feature = "vaults")]
#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistVaultResolver {
    pub fn resolve(&self, vault_id: String) -> Result<String, VaultError> {
        self.inner.resolve(vault_id)
    }

    pub fn bind(&self, vault_id: String, path: String) -> Result<(), VaultError> {
        self.inner.bind(vault_id, path)
    }

    pub fn unbind(&self, vault_id: String) -> Result<(), VaultError> {
        self.inner.unbind(vault_id)
    }
}

// ---------------------------------------------------------------------------
// Constructors
// ---------------------------------------------------------------------------

fn compose_blocking(
    config: AppConfig,
    device_info: DeviceInfo,
    mut options: BundleOptions,
) -> Result<Arc<MistConnect>, StartupError> {
    let tokio_runtime = Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("mist-ffi")
        .build()
        .map_err(|error| StartupError::Executor {
            reason: error.to_string(),
        })?;
    let handle = tokio_runtime.handle().clone();
    options.executor = Some(handle.clone());
    let bundle = tokio_runtime.block_on(MistBundle::create(config, device_info, options))?;
    let (runtime, services) = bundle.into_parts();
    Ok(Arc::new(MistConnect {
        runtime,
        tokio_runtime,
        handle,
        services,
    }))
}

/// Creates the default composed runtime with all compiled-in plugins.
///
/// # Errors
///
/// Returns an error when persistent state, secrets, the Iroh endpoint, or an
/// extension cannot initialize.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn create_mist_connect(
    config: AppConfig,
    device_info: DeviceInfo,
) -> Result<Arc<MistConnect>, StartupError> {
    compose_blocking(config, device_info, BundleOptions::full())
}

/// Creates the minimal core runtime without feature extensions.
///
/// # Errors
///
/// Returns an error when persistent state, secrets, or the Iroh endpoint cannot
/// initialize.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn create_mist_connect_minimal(
    config: AppConfig,
    device_info: DeviceInfo,
) -> Result<Arc<MistConnect>, StartupError> {
    compose_blocking(config, device_info, BundleOptions::default())
}

/// Creates a runtime with a selected plugin subset and optional hooks.
///
/// # Errors
///
/// Returns an error when persistent state, secrets, the Iroh endpoint, or an
/// extension cannot initialize.
#[cfg(feature = "media")]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn create_mist_connect_with_options(
    config: AppConfig,
    device_info: DeviceInfo,
    options: MistConnectOptions,
    media_handler: Option<Box<dyn MediaCommandHandler>>,
    secret_store: Option<Box<dyn SecretStore>>,
) -> Result<Arc<MistConnect>, StartupError> {
    let mut bundle_options = options.into_bundle_options();
    bundle_options.media_command_handler = media_handler.map(Arc::from);
    bundle_options.secret_store = secret_store.map(Arc::from);
    compose_blocking(config, device_info, bundle_options)
}

/// Creates a runtime with a selected plugin subset and optional secret store.
///
/// # Errors
///
/// Returns an error when persistent state, secrets, the Iroh endpoint, or an
/// extension cannot initialize.
#[cfg(not(feature = "media"))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn create_mist_connect_with_options(
    config: AppConfig,
    device_info: DeviceInfo,
    options: MistConnectOptions,
    secret_store: Option<Box<dyn SecretStore>>,
) -> Result<Arc<MistConnect>, StartupError> {
    let mut bundle_options = options.into_bundle_options();
    bundle_options.secret_store = secret_store.map(Arc::from);
    compose_blocking(config, device_info, bundle_options)
}

/// Creates the composed runtime with an embedder-supplied primary secret
/// store, falling back to `SQLite`.
///
/// # Errors
///
/// Returns an error when persistent state, secrets, the Iroh endpoint, or an
/// extension cannot initialize.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn create_mist_connect_with_secrets(
    config: AppConfig,
    device_info: DeviceInfo,
    secret_store: Box<dyn SecretStore>,
) -> Result<Arc<MistConnect>, StartupError> {
    let mut options = BundleOptions::full();
    options.secret_store = Some(Arc::from(secret_store));
    compose_blocking(config, device_info, options)
}

/// Creates the composed runtime with a media command handler attached.
///
/// # Errors
///
/// Returns an error when persistent state, secrets, the Iroh endpoint, or an
/// extension cannot initialize.
#[cfg(feature = "media")]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn create_mist_connect_with_media(
    config: AppConfig,
    device_info: DeviceInfo,
    handler: Box<dyn MediaCommandHandler>,
) -> Result<Arc<MistConnect>, StartupError> {
    let mut options = BundleOptions::full();
    options.media_command_handler = Some(Arc::from(handler));
    compose_blocking(config, device_info, options)
}

/// Creates the composed runtime with a media command handler and embedder
/// primary secret store.
///
/// # Errors
///
/// Returns an error when persistent state, secrets, the Iroh endpoint, or an
/// extension cannot initialize.
#[cfg(feature = "media")]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn create_mist_connect_with_media_and_secrets(
    config: AppConfig,
    device_info: DeviceInfo,
    handler: Box<dyn MediaCommandHandler>,
    secret_store: Box<dyn SecretStore>,
) -> Result<Arc<MistConnect>, StartupError> {
    let mut options = BundleOptions::full();
    options.media_command_handler = Some(Arc::from(handler));
    options.secret_store = Some(Arc::from(secret_store));
    compose_blocking(config, device_info, options)
}

/// Returns the compiled-in plugin set for convenience in bindings.
#[must_use]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn default_plugins() -> Vec<Plugin> {
    available_plugins()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mist_sdk::{DeviceClass, Platform};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::task::{Context, Poll, Waker};

    fn device() -> DeviceInfo {
        DeviceInfo {
            display_name: "ffi-test".to_owned(),
            device_class: DeviceClass::Desktop,
            platform: Platform::Linux,
        }
    }

    fn config(directory: &tempfile::TempDir) -> AppConfig {
        AppConfig {
            app_id: "ffi-test".to_owned(),
            secret_namespace: "ffi-test".to_owned(),
            state_directory: directory.path().to_string_lossy().into_owned(),
        }
    }

    fn poll_block_on<F: Future>(future: F) -> F::Output {
        struct ThreadWaker(AtomicBool);
        impl std::task::Wake for ThreadWaker {
            fn wake(self: Arc<Self>) {
                self.0.store(true, Ordering::SeqCst);
            }
            fn wake_by_ref(self: &Arc<Self>) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let waker_state = Arc::new(ThreadWaker(AtomicBool::new(false)));
        let waker = Waker::from(Arc::clone(&waker_state));
        let mut context = Context::from_waker(&waker);
        let mut future = std::pin::pin!(future);
        loop {
            match future.as_mut().poll(&mut context) {
                Poll::Ready(output) => return output,
                Poll::Pending => {
                    while !waker_state.0.swap(false, Ordering::SeqCst) {
                        std::thread::yield_now();
                    }
                }
            }
        }
    }

    #[test]
    fn default_plugins_cover_every_compiled_builtin() {
        let plugins = default_plugins();
        let expected = available_plugins();
        assert_eq!(plugins, expected);
        #[cfg(feature = "full")]
        assert_eq!(plugins.len(), 6);
    }

    #[test]
    fn options_map_to_bundle_selection_and_inbox() {
        let options = MistConnectOptions {
            plugins: vec![Plugin::Files],
            files_inbox: Some("/tmp/inbox".to_owned()),
            platform_secrets: true,
        };
        let bundle = options.into_bundle_options();
        assert!(bundle.plugins.files);
        assert!(!bundle.plugins.vaults);
        assert_eq!(bundle.files_inbox, Some(PathBuf::from("/tmp/inbox")));
        assert!(bundle.platform_secrets);
        assert!(!bundle.plugins.blobs);
    }

    #[test]
    fn wrapper_futures_execute_without_ambient_tokio_and_runtimes_are_independent() {
        let dir_a = tempfile::TempDir::new().unwrap();
        let dir_b = tempfile::TempDir::new().unwrap();
        let connect_a = compose_blocking(
            config(&dir_a),
            device(),
            BundleOptions {
                local_only: true,
                ..BundleOptions::default()
            },
        )
        .unwrap();
        let connect_b = compose_blocking(
            config(&dir_b),
            device(),
            BundleOptions {
                local_only: true,
                ..BundleOptions::default()
            },
        )
        .unwrap();
        let devices_a = connect_a.device_manager();
        // Poll a wrapper future from a plain std waker with no Tokio context.
        let result = poll_block_on(devices_a.connect("not-an-endpoint".to_owned()));
        assert!(result.is_err());
        let endpoint_b = connect_b.endpoint_id();
        assert!(connect_a.shutdown().is_ok());
        assert_eq!(connect_b.endpoint_id(), endpoint_b);
        assert!(connect_b.shutdown().is_ok());
    }
}

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();
