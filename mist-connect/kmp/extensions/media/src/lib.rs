#![allow(clippy::missing_errors_doc, clippy::needless_pass_by_value)]
//! Optional KMP wrapper for the Mist media extension.

use std::path::PathBuf;
use std::sync::Arc;

use mist_ext_media::{
    Media, MediaCommand, MediaCommandHandler, MediaError, MediaEvent, MediaEventStream,
    MediaExtension, MediaPlayer,
};
use mist_kmp_core::{MistKmpRuntime, StartupError, spawn_on};
use mist_kmp_ext_blobs::MistBlobs;
use tokio::runtime::Handle;

/// Attaches the media extension and returns its service handle.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn attach_media(
    runtime: Arc<MistKmpRuntime>,
    blobs: Arc<MistBlobs>,
    download_directory: String,
    media_command_handler: Option<Box<dyn MediaCommandHandler>>,
) -> Result<Arc<MistMedia>, StartupError> {
    let extension = MediaExtension::new(blobs.service(), PathBuf::from(download_directory));
    if let Some(handler) = media_command_handler {
        extension.set_media_command_handler(Arc::from(handler));
    }
    let media = extension.media();
    let handle = runtime.tokio_handle();
    runtime.attach_extension(extension)?;
    Ok(Arc::new(MistMedia {
        handle,
        inner: media,
    }))
}

#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistMedia {
    handle: Handle,
    inner: Arc<dyn Media>,
}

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

#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistMediaEvents {
    handle: Handle,
    inner: Arc<dyn MediaEventStream>,
}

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

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();
