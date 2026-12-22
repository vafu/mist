#![allow(clippy::missing_errors_doc)]
//! `UniFFI` runtime facade for the Kotlin Multiplatform Mist SDK.
//!
//! The runtime owns its Tokio executor and the minimal Mist core (endpoint,
//! devices, pairing, channels). Feature extensions are attached explicitly by
//! their own KMP extension crates through [`MistKmpRuntime::attach_extension`].

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use mist::{MistFactory, MistRuntime, ShutdownError};
pub use mist_sdk::StartupError;
use mist_sdk::{AppConfig, DeviceInfo, DeviceManager, Extension, Pairing, SecretStore};
use tokio::runtime::{Builder, Handle, Runtime};
use tokio::task::{JoinError, JoinHandle};

/// Options for creating a KMP Mist runtime.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MistKmpOptions {
    /// Use the platform OS secret store under `AppConfig.secret_namespace`
    /// when no primary secret store is supplied.
    pub platform_secrets: bool,
    /// Disable relay networking for isolated tests.
    pub local_only: bool,
}

struct AbortOnDrop<T> {
    handle: JoinHandle<T>,
}

impl<T> Future for AbortOnDrop<T> {
    type Output = Result<T, JoinError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.handle).poll(cx)
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

/// Runs `future` on the owned runtime, aborting the task if the caller drops
/// the returned future.
pub async fn spawn_on<T, F>(handle: &Handle, future: F) -> Result<T, String>
where
    T: Send + 'static,
    F: Future<Output = T> + Send + 'static,
{
    let task = AbortOnDrop {
        handle: handle.spawn(future),
    };
    task.await
        .map_err(|error| format!("Mist KMP runtime task failed: {error}"))
}

/// Minimal Mist runtime with its own Tokio runtime.
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistKmpRuntime {
    runtime: Arc<MistRuntime>,
    tokio_runtime: Runtime,
    handle: Handle,
}

impl std::fmt::Debug for MistKmpRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MistKmpRuntime")
            .field("endpoint_id", &self.runtime.endpoint_id())
            .finish_non_exhaustive()
    }
}

impl MistKmpRuntime {
    /// Returns the owned executor handle for extension wrappers.
    #[must_use]
    pub fn tokio_handle(&self) -> Handle {
        self.handle.clone()
    }

    /// Attaches a Rust extension to this runtime.
    ///
    /// Extension KMP wrapper crates call this from their attach functions.
    pub fn attach_extension(&self, extension: Arc<dyn Extension>) -> Result<(), StartupError> {
        let name = extension.id();
        self.tokio_runtime
            .block_on(self.runtime.attach_extension(extension))
            .map_err(|error| StartupError::Extension {
                name,
                reason: error.to_string(),
            })
    }
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistKmpRuntime {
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

    /// Closes active sessions, attached extensions, and the local endpoint.
    pub fn shutdown(&self) -> Result<(), ShutdownError> {
        self.tokio_runtime.block_on(self.runtime.shutdown())
    }
}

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

/// Creates a minimal KMP Mist runtime.
///
/// Feature extensions are attached afterwards through the extension modules'
/// attach functions.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn create_mist_kmp_runtime(
    config: AppConfig,
    device_info: DeviceInfo,
    options: MistKmpOptions,
    secret_store: Option<Box<dyn SecretStore>>,
) -> Result<Arc<MistKmpRuntime>, StartupError> {
    let tokio_runtime = Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("mist-kmp")
        .build()
        .map_err(|error| StartupError::Executor {
            reason: error.to_string(),
        })?;
    let handle = tokio_runtime.handle().clone();
    let mut factory = MistFactory::new(config, device_info)?.executor(handle.clone());
    if options.local_only {
        factory = factory.local_only();
    }
    if let Some(secret_store) = secret_store {
        factory = factory.secrets_with_fallback(Arc::from(secret_store));
    } else if options.platform_secrets {
        factory = factory.platform_secrets();
    }
    let runtime = tokio_runtime.block_on(factory.create())?;
    Ok(Arc::new(MistKmpRuntime {
        runtime,
        tokio_runtime,
        handle,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mist_sdk::{DeviceClass, Platform};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::task::Waker;

    fn device() -> DeviceInfo {
        DeviceInfo {
            display_name: "kmp-test".to_owned(),
            device_class: DeviceClass::Desktop,
            platform: Platform::Linux,
        }
    }

    fn config(directory: &tempfile::TempDir) -> AppConfig {
        AppConfig {
            app_id: "kmp-test".to_owned(),
            secret_namespace: "kmp-test".to_owned(),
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
    fn minimal_runtime_wrappers_run_without_ambient_tokio() {
        let dir = tempfile::TempDir::new().unwrap();
        let runtime = create_mist_kmp_runtime(
            config(&dir),
            device(),
            MistKmpOptions {
                platform_secrets: false,
                local_only: true,
            },
            None,
        )
        .unwrap();
        assert!(!runtime.endpoint_id().is_empty());
        let devices = runtime.device_manager();
        assert!(poll_block_on(devices.connect("not-an-endpoint".to_owned())).is_err());
        assert!(runtime.shutdown().is_ok());
        assert!(runtime.shutdown().is_ok());
    }
}

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();
