#![allow(clippy::missing_errors_doc, clippy::needless_pass_by_value)]
//! Optional KMP wrapper for the shared Mist blob service.

use std::path::PathBuf;
use std::sync::Arc;

use mist_ext_blobs::{BlobService, BlobsExtension};
use mist_kmp_core::{MistKmpRuntime, StartupError};

/// Handle to the attached Mist blob service.
///
/// Feature extensions take this handle when they are attached to a runtime.
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistBlobs {
    service: Arc<dyn BlobService>,
}

impl MistBlobs {
    /// Returns the shared Rust blob service.
    #[must_use]
    pub fn service(&self) -> Arc<dyn BlobService> {
        Arc::clone(&self.service)
    }
}

/// Attaches the blobs extension and returns its service handle.
///
/// # Errors
///
/// Returns a startup error when the extension cannot be attached.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn attach_blobs(
    runtime: Arc<MistKmpRuntime>,
    data_directory: String,
) -> Result<Arc<MistBlobs>, StartupError> {
    let extension = BlobsExtension::new(PathBuf::from(data_directory));
    let service = extension.service();
    runtime.attach_extension(extension)?;
    Ok(Arc::new(MistBlobs { service }))
}

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();
