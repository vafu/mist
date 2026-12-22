//! `SQLite` fallback for [`mist_sdk::SecretStore`].

use std::fmt::Debug;
use std::sync::Arc;

use mist_sdk::{SecretStore, SecretStoreError};

use crate::storage::StateStore;

#[derive(Debug)]
pub(crate) struct SqliteSecretStore {
    store: Arc<dyn StateStore>,
}

impl SqliteSecretStore {
    pub(crate) fn new(store: Arc<dyn StateStore>) -> Self {
        Self { store }
    }
}

fn storage_error(error: &crate::storage::StoreError) -> SecretStoreError {
    SecretStoreError::Unavailable {
        reason: error.to_string(),
    }
}

impl SecretStore for SqliteSecretStore {
    fn get(&self, key: String) -> Result<Option<Vec<u8>>, SecretStoreError> {
        self.store
            .load_secret(&key)
            .map_err(|error| storage_error(&error))
    }

    fn set(&self, key: String, value: Vec<u8>) -> Result<(), SecretStoreError> {
        self.store
            .save_secret(&key, &value)
            .map_err(|error| storage_error(&error))
    }

    fn delete(&self, key: String) -> Result<(), SecretStoreError> {
        self.store
            .delete_secret(&key)
            .map_err(|error| storage_error(&error))
    }
}
