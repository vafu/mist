#![allow(clippy::missing_errors_doc, clippy::needless_pass_by_value)]
//! Optional KMP wrapper for the Mist clipboard extension.

use std::path::PathBuf;
use std::sync::Arc;

use mist_ext_clipboard::{
    Clipboard, ClipboardContent, ClipboardError, ClipboardEventStream, ClipboardExtension,
    ReceivedClipboard,
};
use mist_kmp_core::{MistKmpRuntime, StartupError, spawn_on};
use mist_kmp_ext_blobs::MistBlobs;
use tokio::runtime::Handle;

/// Attaches the clipboard extension and returns its service handle.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn attach_clipboard(
    runtime: Arc<MistKmpRuntime>,
    blobs: Arc<MistBlobs>,
    download_directory: String,
) -> Result<Arc<MistClipboard>, StartupError> {
    let extension = ClipboardExtension::new(blobs.service(), PathBuf::from(download_directory));
    let clipboard = extension.clipboard();
    let handle = runtime.tokio_handle();
    runtime.attach_extension(extension)?;
    Ok(Arc::new(MistClipboard {
        handle,
        inner: clipboard,
    }))
}

#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistClipboard {
    handle: Handle,
    inner: Arc<dyn Clipboard>,
}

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

#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistClipboardEvents {
    handle: Handle,
    inner: Arc<dyn ClipboardEventStream>,
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistClipboardEvents {
    pub async fn next(&self) -> Result<ReceivedClipboard, ClipboardError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move { inner.next().await }).await {
            Ok(result) => result,
            Err(reason) => Err(ClipboardError::Executor { reason }),
        }
    }
}

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();
