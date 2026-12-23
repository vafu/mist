#![allow(clippy::missing_errors_doc, clippy::needless_pass_by_value)]
//! Optional KMP wrapper for the generic Mist Zipline opaque channel.

use std::sync::Arc;

use mist_ext_zipline::{ZiplineExtension, ZiplineFrame, ZiplineTransport};
use mist_kmp_core::{MistKmpRuntime, StartupError, spawn_on};
use tokio::runtime::Handle;

/// Attaches the generic opaque `zipline` channel and returns its transport handle.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn attach_zipline(runtime: Arc<MistKmpRuntime>) -> Result<Arc<MistZipline>, StartupError> {
    let extension = ZiplineExtension::new();
    let transport = extension.transport();
    let handle = runtime.tokio_handle();
    runtime.attach_extension(extension)?;
    Ok(Arc::new(MistZipline {
        handle,
        inner: transport,
    }))
}

#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistZipline {
    handle: Handle,
    inner: Arc<dyn ZiplineTransport>,
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistZipline {
    pub async fn send(
        &self,
        endpoint_id: String,
        payload: Vec<u8>,
    ) -> Result<(), mist_ext_zipline::ZiplineError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move {
            inner.send(endpoint_id, payload).await
        })
        .await
        {
            Ok(result) => result,
            Err(reason) => Err(mist_ext_zipline::ZiplineError::Executor { reason }),
        }
    }

    #[must_use]
    pub fn subscribe(&self) -> Arc<MistZiplineEvents> {
        Arc::new(MistZiplineEvents {
            handle: self.handle.clone(),
            inner: self.inner.subscribe(),
        })
    }
}

#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistZiplineEvents {
    handle: Handle,
    inner: Arc<dyn mist_ext_zipline::ZiplineEventStream>,
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistZiplineEvents {
    pub async fn next(&self) -> Result<ZiplineFrame, mist_ext_zipline::ZiplineError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move { inner.next().await }).await {
            Ok(result) => result,
            Err(reason) => Err(mist_ext_zipline::ZiplineError::Executor { reason }),
        }
    }
}

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();
