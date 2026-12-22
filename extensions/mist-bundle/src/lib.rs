//! Reusable composition bundle for Mist embedding applications.
//!
//! The bundle owns the boilerplate of building the selected `mist-ext-*`
//! extensions for a state directory, attaching them to a [`MistFactory`], and
//! returning the service handles held by the embedding app. The runtime keeps
//! ownership of every attached extension; consumers keep only service trait
//! objects.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

pub use mist::{MistFactory, MistRuntime};
pub use mist_sdk::{
    AppConfig, DeviceInfo, Extension, ExtensionDescriptor, SecretStore, ShutdownError, StartupError,
};

#[cfg(feature = "blobs")]
use mist_ext_blobs::{BlobService, BlobsExtension};
#[cfg(feature = "clipboard")]
use mist_ext_clipboard::{Clipboard, ClipboardExtension};
#[cfg(feature = "files")]
use mist_ext_files::{FileTransfer, FilesExtension};
#[cfg(feature = "media")]
use mist_ext_media::{Media, MediaCommandHandler, MediaExtension, MediaProvider};
#[cfg(feature = "notifications")]
use mist_ext_notifications::{NotificationChannel, NotificationsExtension};
#[cfg(feature = "vault")]
use mist_ext_vault::{VaultExtension, VaultResolver, Vaults};

/// Selected plugins for one bundle composition.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PluginSelection {
    pub blobs: bool,
    pub notifications: bool,
    pub clipboard: bool,
    pub files: bool,
    pub media: bool,
    pub vaults: bool,
}

impl PluginSelection {
    /// No feature plugins (minimal core runtime).
    #[must_use]
    pub const fn none() -> Self {
        Self {
            blobs: false,
            notifications: false,
            clipboard: false,
            files: false,
            media: false,
            vaults: false,
        }
    }

    /// Every built-in extension, including plugins not compiled into this build.
    #[must_use]
    pub const fn all() -> Self {
        Self {
            blobs: true,
            notifications: true,
            clipboard: true,
            files: true,
            media: true,
            vaults: true,
        }
    }

    /// Every plugin compiled into this build.
    #[must_use]
    pub fn available() -> Self {
        Self {
            blobs: cfg!(feature = "blobs"),
            notifications: cfg!(feature = "notifications"),
            clipboard: cfg!(feature = "clipboard"),
            files: cfg!(feature = "files"),
            media: cfg!(feature = "media"),
            vaults: cfg!(feature = "vault"),
        }
    }

    fn requires_blobs(self) -> bool {
        self.notifications || self.clipboard || self.files || self.media || self.vaults
    }

    fn effective(self) -> Self {
        Self {
            blobs: self.blobs || self.requires_blobs(),
            ..self
        }
    }
}

/// Options for [`MistBundle::create`].
pub struct BundleOptions {
    /// Plugin subset to compose. Dependent features automatically include blobs.
    pub plugins: PluginSelection,
    /// Optional inbox directory for incoming files (`None` accepts offers
    /// without auto-exporting into a directory).
    pub files_inbox: Option<PathBuf>,
    /// Optional platform media backend attached to the media extension.
    #[cfg(feature = "media")]
    pub media_provider: Option<Arc<dyn MediaProvider>>,
    /// Optional callback for media commands addressed to local players.
    #[cfg(feature = "media")]
    pub media_command_handler: Option<Arc<dyn MediaCommandHandler>>,
    /// Use the platform OS secret store under `AppConfig.secret_namespace`
    /// (with `SQLite` fallback).
    pub platform_secrets: bool,
    /// Optional embedder-supplied primary secret store, wrapped with the `SQLite`
    /// fallback (takes precedence over `platform_secrets`).
    pub secret_store: Option<Arc<dyn SecretStore>>,
    /// Disable relay networking (useful for local tests).
    pub local_only: bool,
    /// Explicit executor handle for the runtime tasks.
    pub executor: Option<tokio::runtime::Handle>,
    /// Additional embedder-supplied extensions attached after the built-ins.
    pub custom_extensions: Vec<Arc<dyn Extension>>,
}

impl Default for BundleOptions {
    fn default() -> Self {
        Self {
            plugins: PluginSelection::none(),
            files_inbox: None,
            #[cfg(feature = "media")]
            media_provider: None,
            #[cfg(feature = "media")]
            media_command_handler: None,
            platform_secrets: false,
            secret_store: None,
            local_only: false,
            executor: None,
            custom_extensions: Vec::new(),
        }
    }
}

impl fmt::Debug for BundleOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("BundleOptions");
        debug
            .field("plugins", &self.plugins)
            .field("files_inbox", &self.files_inbox);
        #[cfg(feature = "media")]
        debug
            .field("media_provider", &self.media_provider.is_some())
            .field(
                "media_command_handler",
                &self.media_command_handler.is_some(),
            );
        debug
            .field("platform_secrets", &self.platform_secrets)
            .field("secret_store", &self.secret_store.is_some())
            .field("local_only", &self.local_only)
            .field("executor", &self.executor.is_some())
            .field("custom_extensions", &self.custom_extensions.len())
            .finish()
    }
}

impl BundleOptions {
    /// Options selecting every plugin compiled into this build with default
    /// directories and no platform hooks.
    #[must_use]
    pub fn full() -> Self {
        Self {
            plugins: PluginSelection::available(),
            ..Self::default()
        }
    }
}

/// Service handles exposed by the selected extensions.
#[derive(Clone, Default)]
pub struct Services {
    #[cfg(feature = "blobs")]
    pub blobs: Option<Arc<dyn BlobService>>,
    #[cfg(feature = "notifications")]
    pub notifications: Option<Arc<dyn NotificationChannel>>,
    #[cfg(feature = "clipboard")]
    pub clipboard: Option<Arc<dyn Clipboard>>,
    #[cfg(feature = "media")]
    pub media: Option<Arc<dyn Media>>,
    #[cfg(feature = "files")]
    pub files: Option<Arc<dyn FileTransfer>>,
    #[cfg(feature = "vault")]
    pub vaults: Option<Arc<dyn Vaults>>,
    #[cfg(feature = "vault")]
    pub vault_resolver: Option<Arc<dyn VaultResolver>>,
}

impl fmt::Debug for Services {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("Services");
        #[cfg(feature = "blobs")]
        debug.field("blobs", &self.blobs.is_some());
        #[cfg(feature = "notifications")]
        debug.field("notifications", &self.notifications.is_some());
        #[cfg(feature = "clipboard")]
        debug.field("clipboard", &self.clipboard.is_some());
        #[cfg(feature = "media")]
        debug.field("media", &self.media.is_some());
        #[cfg(feature = "files")]
        debug.field("files", &self.files.is_some());
        #[cfg(feature = "vault")]
        debug
            .field("vaults", &self.vaults.is_some())
            .field("vault_resolver", &self.vault_resolver.is_some());
        debug.finish()
    }
}

/// Running runtime plus the service handles of its selected extensions.
#[derive(Debug)]
pub struct MistBundle {
    runtime: Arc<MistRuntime>,
    services: Services,
    descriptors: Vec<ExtensionDescriptor>,
}

impl MistBundle {
    /// Builds the factory, composes and attaches the selected extensions, and
    /// binds the runtime.
    ///
    /// # Errors
    ///
    /// Returns a [`StartupError`] when state, secrets, endpoint binding, or an
    /// extension fails to initialize.
    pub async fn create(
        config: AppConfig,
        device_info: DeviceInfo,
        options: BundleOptions,
    ) -> Result<Self, StartupError> {
        validate_compiled(options.plugins)?;
        #[allow(unused_variables)]
        let state_directory = PathBuf::from(&config.state_directory);
        let mut factory = MistFactory::new(config, device_info)?;
        if let Some(handle) = options.executor.clone() {
            factory = factory.executor(handle);
        }
        if options.local_only {
            factory = factory.local_only();
        }
        if let Some(secret_store) = options.secret_store.clone() {
            factory = factory.secrets_with_fallback(secret_store);
        } else if options.platform_secrets {
            factory = factory.platform_secrets();
        }

        let plugins = options.plugins.effective();
        #[allow(unused_mut)]
        let mut services = Services::default();
        let mut descriptors = Vec::new();
        #[cfg(feature = "blobs")]
        #[allow(unused_assignments)]
        let mut blobs: Option<Arc<dyn BlobService>> = None;

        #[cfg(feature = "blobs")]
        if plugins.blobs {
            let extension = BlobsExtension::new(state_directory.join("blobs"));
            register_descriptor(&mut descriptors, extension.descriptor())?;
            blobs = Some(extension.service());
            services.blobs = blobs.clone();
            factory = factory.extension(extension);
        }
        #[cfg(not(feature = "blobs"))]
        let _ = plugins.blobs;

        #[cfg(feature = "notifications")]
        if plugins.notifications {
            let extension = NotificationsExtension::new(
                required_blobs(blobs.as_ref())?,
                state_directory.join("notifications"),
            );
            register_descriptor(&mut descriptors, extension.descriptor())?;
            services.notifications = Some(extension.channel());
            factory = factory.extension(extension);
        }

        #[cfg(feature = "clipboard")]
        if plugins.clipboard {
            let extension = ClipboardExtension::new(
                required_blobs(blobs.as_ref())?,
                state_directory.join("clipboard"),
            );
            register_descriptor(&mut descriptors, extension.descriptor())?;
            services.clipboard = Some(extension.clipboard());
            factory = factory.extension(extension);
        }

        #[cfg(feature = "files")]
        if plugins.files {
            let extension =
                FilesExtension::new(required_blobs(blobs.as_ref())?, options.files_inbox.clone());
            register_descriptor(&mut descriptors, extension.descriptor())?;
            services.files = Some(extension.files());
            factory = factory.extension(extension);
        }

        #[cfg(feature = "media")]
        if plugins.media {
            let extension = MediaExtension::new(
                required_blobs(blobs.as_ref())?,
                state_directory.join("media"),
            );
            register_descriptor(&mut descriptors, extension.descriptor())?;
            if let Some(provider) = options.media_provider.as_ref() {
                extension.attach_media(provider);
            }
            if let Some(handler) = options.media_command_handler.as_ref() {
                extension.set_media_command_handler(Arc::clone(handler));
            }
            services.media = Some(extension.media());
            factory = factory.extension(extension);
        }

        #[cfg(feature = "vault")]
        if plugins.vaults {
            let extension = VaultExtension::new(
                required_blobs(blobs.as_ref())?,
                state_directory.join("docs"),
            );
            register_descriptor(&mut descriptors, extension.descriptor())?;
            services.vaults = Some(extension.vaults());
            services.vault_resolver = Some(extension.resolver());
            factory = factory.extension(extension);
        }

        for extension in options.custom_extensions {
            register_descriptor(&mut descriptors, extension.descriptor())?;
            factory = factory.extension(extension);
        }

        let runtime = factory.create().await?;
        Ok(Self {
            runtime,
            services,
            descriptors,
        })
    }

    /// Returns the running runtime.
    #[must_use]
    pub fn runtime(&self) -> &Arc<MistRuntime> {
        &self.runtime
    }

    /// Returns the selected service handles.
    #[must_use]
    pub fn services(&self) -> &Services {
        &self.services
    }

    /// Returns the descriptors of the composed extensions in attach order.
    #[must_use]
    pub fn descriptors(&self) -> &[ExtensionDescriptor] {
        &self.descriptors
    }

    /// Consumes the bundle into the runtime and service handles.
    #[must_use]
    pub fn into_parts(self) -> (Arc<MistRuntime>, Services) {
        (self.runtime, self.services)
    }
}

fn validate_compiled(plugins: PluginSelection) -> Result<(), StartupError> {
    let checks = [
        (plugins.blobs, cfg!(feature = "blobs"), "blobs"),
        (
            plugins.notifications,
            cfg!(feature = "notifications"),
            "notifications",
        ),
        (plugins.clipboard, cfg!(feature = "clipboard"), "clipboard"),
        (plugins.files, cfg!(feature = "files"), "files"),
        (plugins.media, cfg!(feature = "media"), "media"),
        (plugins.vaults, cfg!(feature = "vault"), "vaults"),
    ];
    for (requested, compiled, name) in checks {
        if requested && !compiled {
            return Err(StartupError::Extension {
                name: name.to_owned(),
                reason: "plugin is not compiled into this build".to_owned(),
            });
        }
    }
    Ok(())
}

#[cfg(feature = "blobs")]
#[allow(dead_code)]
fn required_blobs(
    blobs: Option<&Arc<dyn BlobService>>,
) -> Result<Arc<dyn BlobService>, StartupError> {
    blobs.cloned().ok_or_else(|| StartupError::Extension {
        name: "blobs".to_owned(),
        reason: "blob service is required by the selected plugins".to_owned(),
    })
}

fn register_descriptor(
    descriptors: &mut Vec<ExtensionDescriptor>,
    descriptor: ExtensionDescriptor,
) -> Result<(), StartupError> {
    mist_sdk::validate_descriptor(&descriptor, descriptors).map_err(|error| {
        StartupError::Extension {
            name: error.name,
            reason: error.reason,
        }
    })?;
    descriptors.push(descriptor);
    Ok(())
}
