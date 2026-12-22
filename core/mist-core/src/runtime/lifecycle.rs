//! Shared runtime lifecycle state and closed notification.

use std::sync::{Arc, Mutex, PoisonError};

use mist_sdk::HostError;
use tokio::sync::watch;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LifecycleState {
    Running,
    ShuttingDown,
    Closed,
}

#[derive(Debug)]
pub(crate) struct Lifecycle {
    state: Mutex<LifecycleState>,
    closed: watch::Sender<bool>,
}

impl Lifecycle {
    pub(crate) fn new() -> Arc<Self> {
        let (closed, _) = watch::channel(false);
        Arc::new(Self {
            state: Mutex::new(LifecycleState::Running),
            closed,
        })
    }

    pub(crate) fn state(&self) -> LifecycleState {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn is_running(&self) -> bool {
        self.state() == LifecycleState::Running
    }

    pub(crate) fn check_running(&self) -> Result<(), HostError> {
        if self.is_running() {
            Ok(())
        } else {
            Err(HostError::Closed)
        }
    }

    /// Transitions `Running` to `ShuttingDown` and wakes closed waiters.
    /// Returns `true` when this call started shutdown.
    pub(crate) fn begin_shutdown(&self) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if *state != LifecycleState::Running {
            return false;
        }
        *state = LifecycleState::ShuttingDown;
        drop(state);
        self.closed.send_replace(true);
        true
    }

    pub(crate) fn mark_closed(&self) {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = LifecycleState::Closed;
        self.closed.send_replace(true);
    }

    pub(crate) fn subscribe_closed(&self) -> watch::Receiver<bool> {
        self.closed.subscribe()
    }

    pub(crate) async fn closed(&self) {
        let mut receiver = self.subscribe_closed();
        if *receiver.borrow() {
            return;
        }
        loop {
            if receiver.changed().await.is_err() {
                return;
            }
            if *receiver.borrow() {
                return;
            }
        }
    }
}
