//! Shared native executor used by generated bindings and core tasks.

use std::future::Future;
use std::sync::OnceLock;

use tokio::runtime::{Builder, Runtime};
use tokio::task::JoinHandle;

static BINDING_RUNTIME: OnceLock<Result<Runtime, String>> = OnceLock::new();

fn binding_runtime() -> Result<&'static Runtime, String> {
    match BINDING_RUNTIME.get_or_init(|| {
        Builder::new_multi_thread()
            .enable_all()
            .thread_name("mist-core")
            .build()
            .map_err(|error| error.to_string())
    }) {
        Ok(runtime) => Ok(runtime),
        Err(reason) => Err(reason.clone()),
    }
}

/// Spawns a fire-and-forget task on the shared Mist runtime.
pub fn spawn(future: impl Future<Output = ()> + Send + 'static) {
    if let Ok(runtime) = binding_runtime() {
        runtime.spawn(future);
    }
}

/// Spawns a blocking task on the shared Mist runtime.
pub fn spawn_blocking(task: impl FnOnce() + Send + 'static) {
    if let Ok(runtime) = binding_runtime() {
        runtime.spawn_blocking(task);
    }
}

/// Runs `future` on the shared Mist runtime and awaits its output.
///
/// # Errors
///
/// Returns an error when the runtime cannot be created or the task fails.
pub async fn run<F>(future: F) -> Result<F::Output, String>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    binding_runtime()?
        .spawn(future)
        .await
        .map_err(|error| error.to_string())
}

/// Spawns a task on the shared Mist runtime, returning its join handle.
///
/// # Errors
///
/// Returns an error when the runtime cannot be created.
pub fn spawn_task<F>(future: F) -> Result<JoinHandle<F::Output>, String>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    Ok(binding_runtime()?.spawn(future))
}
