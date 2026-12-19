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

use super::{SecretError, SecretStore};

const SERVICE: &str = "io.github.vafu.mist";

enum Command {
    Get(String, Sender<Result<Option<Vec<u8>>, SecretError>>),
    Set(String, Vec<u8>, Sender<Result<(), SecretError>>),
    Delete(String, Sender<Result<(), SecretError>>),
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
    pub(crate) fn open() -> Option<Self> {
        let (ready_tx, ready_rx) = mpsc::channel();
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
                            let _ = reply.send(get_entry(&store, &key));
                        }
                        Command::Set(key, value, reply) => {
                            let _ = reply.send(set_entry(&store, &key, &value));
                        }
                        Command::Delete(key, reply) => {
                            let _ = reply.send(delete_entry(&store, &key));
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
        command: impl FnOnce(Sender<Result<T, SecretError>>) -> Command,
    ) -> Result<T, SecretError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.commands
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .send(command(reply_tx))
            .map_err(|_| SecretError::Platform {
                reason: "secret service worker is not running".to_owned(),
            })?;
        reply_rx.recv().map_err(|_| SecretError::Platform {
            reason: "secret service worker dropped the request".to_owned(),
        })?
    }
}

impl SecretStore for SecretServiceStore {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, SecretError> {
        let key = key.to_owned();
        self.send(|reply| Command::Get(key, reply))
    }

    fn set(&self, key: &str, value: &[u8]) -> Result<(), SecretError> {
        let key = key.to_owned();
        let value = value.to_vec();
        self.send(|reply| Command::Set(key, value, reply))
    }

    fn delete(&self, key: &str) -> Result<(), SecretError> {
        let key = key.to_owned();
        self.send(|reply| Command::Delete(key, reply))
    }
}

fn entry(store: &Arc<CredentialStore>, key: &str) -> Result<Entry, SecretError> {
    Entry::new_in_store(store, SERVICE, key).map_err(|error| platform_error(&error))
}

fn get_entry(store: &Arc<CredentialStore>, key: &str) -> Result<Option<Vec<u8>>, SecretError> {
    let entry = entry(store, key)?;
    match entry.get_secret() {
        Ok(secret) => Ok(Some(secret)),
        Err(keyring_core::Error::NoEntry) => Ok(None),
        Err(error) => Err(platform_error(&error)),
    }
}

fn set_entry(store: &Arc<CredentialStore>, key: &str, value: &[u8]) -> Result<(), SecretError> {
    entry(store, key)?
        .set_secret(value)
        .map_err(|error| platform_error(&error))
}

fn delete_entry(store: &Arc<CredentialStore>, key: &str) -> Result<(), SecretError> {
    let entry = entry(store, key)?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
        Err(error) => Err(platform_error(&error)),
    }
}

fn platform_error(error: &keyring_core::Error) -> SecretError {
    SecretError::Platform {
        reason: error.to_string(),
    }
}
