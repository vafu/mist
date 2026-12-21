//! Linux Secret Service implementation of [`super::SecretStore`].
//!
//! The `zbus-secret-service-keyring-store` backend is synchronous and starts a
//! nested Tokio runtime for its blocking D-Bus calls. To keep calls safe from
//! inside an async runtime, all keyring operations run on one dedicated worker
//! thread.

use std::fmt::Debug;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};

use keyring_core::{CredentialStore, Entry};
use zbus_secret_service_keyring_store::Store;

use mist_sdk::{SecretStore, SecretStoreError};

enum Command {
    Get(String, Sender<Result<Option<Vec<u8>>, SecretStoreError>>),
    Set(String, Vec<u8>, Sender<Result<(), SecretStoreError>>),
    Delete(String, Sender<Result<(), SecretStoreError>>),
}

pub(crate) struct SecretServiceStore {
    commands: Mutex<Sender<Command>>,
}

impl Debug for SecretServiceStore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SecretServiceStore")
            .finish_non_exhaustive()
    }
}

impl SecretServiceStore {
    /// Opens the Secret Service store for the given `service` namespace.
    ///
    /// All entries live under `service` in the OS keyring, so distinct apps
    /// or runtimes can be isolated by passing different service names.
    pub(crate) fn open(service: &str) -> Option<Self> {
        let (ready_tx, ready_rx) = mpsc::channel();
        let service = service.to_owned();
        std::thread::Builder::new()
            .name("mist-secret-service".to_owned())
            .spawn(move || {
                let Ok(store) = Store::new() else {
                    let _ = ready_tx.send(None);
                    return;
                };
                let store: Arc<CredentialStore> = store;
                let (command_tx, command_rx) = mpsc::channel();
                let _ = ready_tx.send(Some(command_tx));
                while let Ok(command) = command_rx.recv() {
                    match command {
                        Command::Get(key, reply) => {
                            let _ = reply.send(get_entry(&store, &service, &key));
                        }
                        Command::Set(key, value, reply) => {
                            let _ = reply.send(set_entry(&store, &service, &key, &value));
                        }
                        Command::Delete(key, reply) => {
                            let _ = reply.send(delete_entry(&store, &service, &key));
                        }
                    }
                }
            })
            .ok()?;
        ready_rx.recv().ok()?.map(|commands| Self {
            commands: Mutex::new(commands),
        })
    }

    fn send<T>(
        &self,
        command: impl FnOnce(Sender<Result<T, SecretStoreError>>) -> Command,
    ) -> Result<T, SecretStoreError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.commands
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .send(command(reply_tx))
            .map_err(|_| SecretStoreError::Failed {
                reason: "secret service worker is not running".to_owned(),
            })?;
        reply_rx.recv().map_err(|_| SecretStoreError::Failed {
            reason: "secret service worker dropped the request".to_owned(),
        })?
    }
}

impl SecretStore for SecretServiceStore {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, SecretStoreError> {
        let key = key.to_owned();
        self.send(|reply| Command::Get(key, reply))
    }

    fn set(&self, key: &str, value: &[u8]) -> Result<(), SecretStoreError> {
        let key = key.to_owned();
        let value = value.to_vec();
        self.send(|reply| Command::Set(key, value, reply))
    }

    fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
        let key = key.to_owned();
        self.send(|reply| Command::Delete(key, reply))
    }
}

fn entry(
    store: &Arc<CredentialStore>,
    service: &str,
    key: &str,
) -> Result<Entry, SecretStoreError> {
    Entry::new_in_store(store, service, key).map_err(|error| platform_error(&error))
}

fn get_entry(
    store: &Arc<CredentialStore>,
    service: &str,
    key: &str,
) -> Result<Option<Vec<u8>>, SecretStoreError> {
    let entry = entry(store, service, key)?;
    match entry.get_secret() {
        Ok(secret) => Ok(Some(secret)),
        Err(keyring_core::Error::NoEntry) => Ok(None),
        Err(error) => Err(platform_error(&error)),
    }
}

fn set_entry(
    store: &Arc<CredentialStore>,
    service: &str,
    key: &str,
    value: &[u8],
) -> Result<(), SecretStoreError> {
    entry(store, service, key)?
        .set_secret(value)
        .map_err(|error| platform_error(&error))
}

fn delete_entry(
    store: &Arc<CredentialStore>,
    service: &str,
    key: &str,
) -> Result<(), SecretStoreError> {
    let entry = entry(store, service, key)?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
        Err(error) => Err(platform_error(&error)),
    }
}

fn platform_error(error: &keyring_core::Error) -> SecretStoreError {
    SecretStoreError::Failed {
        reason: error.to_string(),
    }
}
