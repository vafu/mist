#![allow(clippy::missing_errors_doc, clippy::needless_pass_by_value)]
//! Optional KMP wrapper for the Mist file transfer extension.

use std::path::PathBuf;
use std::sync::Arc;

use mist_ext_files::{
    FileInboxStream, FileOffer, FileOfferStream, FileShare, FileTransfer, FilesExtension,
    ReceivedFile, TransferError,
};
use mist_kmp_core::{MistKmpRuntime, StartupError, spawn_on};
use mist_kmp_ext_blobs::MistBlobs;
use tokio::runtime::Handle;

/// Attaches the files extension and returns its transfer service handle.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn attach_files(
    runtime: Arc<MistKmpRuntime>,
    blobs: Arc<MistBlobs>,
    inbox_directory: Option<String>,
) -> Result<Arc<MistFiles>, StartupError> {
    let extension = FilesExtension::new(blobs.service(), inbox_directory.map(PathBuf::from));
    let files = extension.files();
    let handle = runtime.tokio_handle();
    runtime.attach_extension(extension)?;
    Ok(Arc::new(MistFiles {
        handle,
        inner: files,
    }))
}

#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistFiles {
    handle: Handle,
    inner: Arc<dyn FileTransfer>,
}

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

#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistFileOffers {
    handle: Handle,
    inner: Arc<dyn FileOfferStream>,
}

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

#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistFileInbox {
    handle: Handle,
    inner: Arc<dyn FileInboxStream>,
}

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

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();
