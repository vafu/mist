#![allow(clippy::missing_errors_doc, clippy::needless_pass_by_value)]
//! Optional KMP wrapper for the Mist vault extension.

use std::path::PathBuf;
use std::sync::Arc;

use mist_ext_vault::{
    Vault, VaultAccess, VaultError, VaultExtension, VaultMember, VaultResolver, Vaults,
};
use mist_kmp_core::{MistKmpRuntime, StartupError, spawn_on};
use mist_kmp_ext_blobs::MistBlobs;
use tokio::runtime::Handle;

/// Attaches the vault extension and returns its service handles.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn attach_vaults(
    runtime: Arc<MistKmpRuntime>,
    blobs: Arc<MistBlobs>,
    docs_directory: String,
) -> Result<Arc<MistVaultServices>, StartupError> {
    let extension = VaultExtension::new(blobs.service(), PathBuf::from(docs_directory));
    let vaults = extension.vaults();
    let resolver = extension.resolver();
    let handle = runtime.tokio_handle();
    runtime.attach_extension(extension)?;
    Ok(Arc::new(MistVaultServices {
        handle,
        vaults,
        resolver,
    }))
}

#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistVaultServices {
    handle: Handle,
    vaults: Arc<dyn Vaults>,
    resolver: Arc<dyn VaultResolver>,
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistVaultServices {
    #[must_use]
    pub fn vaults(&self) -> Arc<MistVaults> {
        Arc::new(MistVaults {
            handle: self.handle.clone(),
            inner: Arc::clone(&self.vaults),
        })
    }

    #[must_use]
    pub fn resolver(&self) -> Arc<MistVaultResolver> {
        Arc::new(MistVaultResolver {
            handle: self.handle.clone(),
            inner: Arc::clone(&self.resolver),
        })
    }
}

#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistVaults {
    handle: Handle,
    inner: Arc<dyn Vaults>,
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistVaults {
    pub async fn create(&self, name: String, path: String) -> Result<Vault, VaultError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move { inner.create(name, path).await }).await {
            Ok(result) => result,
            Err(reason) => Err(VaultError::Executor { reason }),
        }
    }

    pub fn list(&self) -> Result<Vec<Vault>, VaultError> {
        self.inner.list()
    }

    pub fn members(&self, vault_id: String) -> Result<Vec<VaultMember>, VaultError> {
        self.inner.members(vault_id)
    }

    pub async fn grant(
        &self,
        vault_id: String,
        endpoint_id: String,
        access: VaultAccess,
    ) -> Result<VaultMember, VaultError> {
        let inner = Arc::clone(&self.inner);
        match spawn_on(&self.handle, async move {
            inner.grant(vault_id, endpoint_id, access).await
        })
        .await
        {
            Ok(result) => result,
            Err(reason) => Err(VaultError::Executor { reason }),
        }
    }
}

#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistVaultResolver {
    #[allow(dead_code)]
    handle: Handle,
    inner: Arc<dyn VaultResolver>,
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl MistVaultResolver {
    pub fn resolve(&self, vault_id: String) -> Result<String, VaultError> {
        self.inner.resolve(vault_id)
    }

    pub fn bind(&self, vault_id: String, path: String) -> Result<(), VaultError> {
        self.inner.bind(vault_id, path)
    }

    pub fn unbind(&self, vault_id: String) -> Result<(), VaultError> {
        self.inner.unbind(vault_id)
    }
}

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();
