//! Local, per-device resolution of vaults to filesystem directories.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use mist_app_contract::{VaultError, VaultResolver};

use crate::storage::{StateStore, StoreError};

/// Resolves vault identifiers to local directories stored in `SQLite`.
#[derive(Clone, Debug)]
pub(crate) struct SqliteVaultResolver {
    store: Arc<dyn StateStore>,
}

impl SqliteVaultResolver {
    pub(crate) fn new(store: Arc<dyn StateStore>) -> Self {
        Self { store }
    }
}

impl VaultResolver for SqliteVaultResolver {
    fn resolve(&self, vault_id: String) -> Result<Option<PathBuf>, VaultError> {
        let store = self.store.as_ref();
        if store
            .load_vault(&vault_id)
            .map_err(|error| storage_error(&error))?
            .is_none()
        {
            return Err(VaultError::UnknownVault { vault_id });
        }
        store
            .load_vault_location(&vault_id)
            .map_err(|error| storage_error(&error))
    }

    fn bind(&self, vault_id: String, path: PathBuf) -> Result<(), VaultError> {
        let store = self.store.as_ref();
        if store
            .load_vault(&vault_id)
            .map_err(|error| storage_error(&error))?
            .is_none()
        {
            return Err(VaultError::UnknownVault { vault_id });
        }
        let path = canonical_directory(&path)?;
        if let Some(owner) = store
            .vault_id_for_location(&path)
            .map_err(|error| storage_error(&error))?
            && owner != vault_id
        {
            return Err(VaultError::PathInUse {
                path: path.to_string_lossy().into_owned(),
            });
        }
        store
            .set_vault_location(&vault_id, &path)
            .map_err(|error| storage_error(&error))
    }

    fn unbind(&self, vault_id: String) -> Result<(), VaultError> {
        self.store
            .remove_vault_location(&vault_id)
            .map_err(|error| storage_error(&error))
    }
}

/// Validates that `path` is an existing directory and returns its canonical form.
pub(crate) fn canonical_directory(path: &Path) -> Result<PathBuf, VaultError> {
    if !path.is_absolute() {
        return Err(VaultError::InvalidPath {
            reason: format!("{} is not an absolute path", path.display()),
        });
    }
    let canonical = std::fs::canonicalize(path).map_err(|error| VaultError::InvalidPath {
        reason: format!("{} cannot be resolved: {error}", path.display()),
    })?;
    let metadata = std::fs::metadata(&canonical).map_err(|error| VaultError::InvalidPath {
        reason: format!("{} cannot be read: {error}", canonical.display()),
    })?;
    if !metadata.is_dir() {
        return Err(VaultError::InvalidPath {
            reason: format!("{} is not a directory", canonical.display()),
        });
    }
    Ok(canonical)
}

fn storage_error(error: &StoreError) -> VaultError {
    VaultError::Storage {
        reason: error.to_string(),
    }
}
