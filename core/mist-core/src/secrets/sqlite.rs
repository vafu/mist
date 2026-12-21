//! `SQLite` fallback for [`super::SecretStore`].

use std::fmt::Debug;
use std::sync::Arc;

use super::{SecretError, SecretStore};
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

impl SecretStore for SqliteSecretStore {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, SecretError> {
        Ok(self.store.load_secret(key)?)
    }

    fn set(&self, key: &str, value: &[u8]) -> Result<(), SecretError> {
        Ok(self.store.save_secret(key, value)?)
    }

    fn delete(&self, key: &str) -> Result<(), SecretError> {
        Ok(self.store.delete_secret(key)?)
    }
}
