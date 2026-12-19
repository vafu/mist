use std::sync::Arc;
use std::time::Duration;

use mist_app_contract::{
    DeviceClass, DeviceInfo, MistApp, Platform, VaultAccess, VaultError,
};
use mist_core::host::MistFactory;
use tempfile::TempDir;

fn device(name: &str) -> DeviceInfo {
    DeviceInfo {
        display_name: name.to_owned(),
        device_class: DeviceClass::Desktop,
        platform: Platform::Linux,
    }
}

async fn runtime(directory: &TempDir, name: &str) -> Arc<dyn MistApp> {
    MistFactory::new(directory.path(), device(name))
        .unwrap()
        .local_only()
        .create()
        .await
        .unwrap()
}

async fn pair(creator: &Arc<dyn MistApp>, invited: &Arc<dyn MistApp>) {
    let offer = creator.pairing().initiate().unwrap();
    let waiting = {
        let pairing = creator.pairing();
        tokio::spawn(async move { pairing.wait_for_peer().await })
    };
    invited.pairing().accept(offer).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn creates_vault_and_distributes_key_to_paired_device() {
    let hub_dir = TempDir::new().unwrap();
    let phone_dir = TempDir::new().unwrap();
    let hub = runtime(&hub_dir, "hub").await;
    let phone = runtime(&phone_dir, "phone").await;
    pair(&hub, &phone).await;

    let vault_dir = TempDir::new().unwrap();
    let vault = hub
        .vaults()
        .create("Notes".to_owned(), vault_dir.path().to_path_buf())
        .await
        .unwrap();
    assert_eq!(vault.name, "Notes");
    assert_eq!(vault.access, VaultAccess::Write);
    assert!(!vault.vault_id.is_empty());

    let listed = hub.vaults().list().unwrap();
    assert_eq!(listed, vec![vault.clone()]);

    let members = hub.vaults().members(vault.vault_id.clone()).unwrap();
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].endpoint_id, hub.endpoint_id());
    assert!(members[0].granted);

    let granted = hub
        .vaults()
        .grant(vault.vault_id.clone(), phone.endpoint_id(), VaultAccess::Read)
        .await
        .unwrap();
    assert_eq!(granted.endpoint_id, phone.endpoint_id());
    assert_eq!(granted.access, VaultAccess::Read);
    assert!(granted.granted);
    assert_eq!(granted.device.display_name, "phone");

    let phone_vaults = phone.vaults().list().unwrap();
    assert_eq!(phone_vaults.len(), 1);
    assert_eq!(phone_vaults[0].vault_id, vault.vault_id);
    assert_eq!(phone_vaults[0].name, "Notes");
    assert_eq!(phone_vaults[0].access, VaultAccess::Read);

    let phone_members = phone.vaults().members(vault.vault_id.clone()).unwrap();
    assert_eq!(phone_members.len(), 2);
    assert!(phone_members.iter().all(|member| member.granted));

    let hub_members = hub.vaults().members(vault.vault_id.clone()).unwrap();
    let phone_member = hub_members
        .iter()
        .find(|member| member.endpoint_id == phone.endpoint_id())
        .unwrap();
    assert!(phone_member.granted);
    assert_eq!(phone_member.access, VaultAccess::Read);

    hub.shutdown().await;
    phone.shutdown().await;
}

#[tokio::test]
async fn validates_vault_names_and_targets() {
    let hub_dir = TempDir::new().unwrap();
    let vault_dir = TempDir::new().unwrap();
    let other_dir = TempDir::new().unwrap();
    let hub = runtime(&hub_dir, "hub").await;

    assert!(matches!(
        hub.vaults()
            .create("   ".to_owned(), vault_dir.path().to_path_buf())
            .await,
        Err(VaultError::InvalidName)
    ));
    assert!(matches!(
        hub.vaults()
            .create("x".repeat(129), vault_dir.path().to_path_buf())
            .await,
        Err(VaultError::InvalidName)
    ));
    assert!(matches!(
        hub.vaults().members("missing".to_owned()),
        Err(VaultError::UnknownVault { .. })
    ));
    let vault = hub
        .vaults()
        .create("Notes".to_owned(), vault_dir.path().to_path_buf())
        .await
        .unwrap();
    assert!(matches!(
        hub.vaults()
            .create("Other".to_owned(), vault_dir.path().to_path_buf())
            .await,
        Err(VaultError::PathInUse { .. })
    ));
    assert!(matches!(
        hub.vaults()
            .create("Other".to_owned(), other_dir.path().join("missing"))
            .await,
        Err(VaultError::InvalidPath { .. })
    ));
    assert!(matches!(
        hub.vaults()
            .grant(vault.vault_id.clone(), "not-an-endpoint".to_owned(), VaultAccess::Read)
            .await,
        Err(VaultError::InvalidEndpointId { .. })
    ));
    assert!(matches!(
        hub.vaults()
            .grant(vault.vault_id.clone(), hub.endpoint_id(), VaultAccess::Read)
            .await,
        Err(VaultError::UnknownDevice { .. })
    ));
    assert!(matches!(
        hub.vaults()
            .grant("missing".to_owned(), hub.endpoint_id(), VaultAccess::Read)
            .await,
        Err(VaultError::UnknownVault { .. })
    ));

    hub.shutdown().await;
}

#[tokio::test]
async fn vault_and_key_survive_restart() {
    let hub_dir = TempDir::new().unwrap();
    let vault_dir = TempDir::new().unwrap();
    let hub = runtime(&hub_dir, "hub").await;
    let vault = hub
        .vaults()
        .create("Notes".to_owned(), vault_dir.path().to_path_buf())
        .await
        .unwrap();
    let endpoint_id = hub.endpoint_id();
    hub.shutdown().await;
    drop(hub);

    let restarted = runtime(&hub_dir, "hub").await;
    assert_eq!(restarted.endpoint_id(), endpoint_id);
    assert_eq!(restarted.vaults().list().unwrap(), vec![vault]);
    assert_eq!(
        restarted
            .vault_resolver()
            .resolve(restarted.vaults().list().unwrap()[0].vault_id.clone())
            .unwrap(),
        Some(std::fs::canonicalize(vault_dir.path()).unwrap())
    );
    restarted.shutdown().await;
}

#[tokio::test]
async fn resolver_binds_resolves_and_unbinds_local_locations() {
    let hub_dir = TempDir::new().unwrap();
    let phone_dir = TempDir::new().unwrap();
    let first_dir = TempDir::new().unwrap();
    let second_dir = TempDir::new().unwrap();
    let hub = runtime(&hub_dir, "hub").await;
    let phone = runtime(&phone_dir, "phone").await;
    pair(&hub, &phone).await;

    let vault = hub
        .vaults()
        .create("Notes".to_owned(), first_dir.path().to_path_buf())
        .await
        .unwrap();
    hub.vaults()
        .grant(vault.vault_id.clone(), phone.endpoint_id(), VaultAccess::Read)
        .await
        .unwrap();

    let canonical_first = std::fs::canonicalize(first_dir.path()).unwrap();
    let canonical_second = std::fs::canonicalize(second_dir.path()).unwrap();
    assert_eq!(
        hub.vault_resolver().resolve(vault.vault_id.clone()).unwrap(),
        Some(canonical_first)
    );
    // Grants do not assign a local location on the receiving device.
    assert_eq!(
        phone
            .vault_resolver()
            .resolve(vault.vault_id.clone())
            .unwrap(),
        None
    );

    // Rebind the same vault to a different directory.
    hub.vault_resolver()
        .bind(vault.vault_id.clone(), second_dir.path().to_path_buf())
        .unwrap();
    assert_eq!(
        hub.vault_resolver().resolve(vault.vault_id.clone()).unwrap(),
        Some(canonical_second)
    );
    assert!(matches!(
        hub.vault_resolver()
            .bind("missing".to_owned(), second_dir.path().to_path_buf()),
        Err(VaultError::UnknownVault { .. })
    ));
    assert!(matches!(
        hub.vault_resolver()
            .bind(vault.vault_id.clone(), "relative/path".into()),
        Err(VaultError::InvalidPath { .. })
    ));

    hub.vault_resolver().unbind(vault.vault_id.clone()).unwrap();
    assert_eq!(
        hub.vault_resolver().resolve(vault.vault_id.clone()).unwrap(),
        None
    );
    assert!(matches!(
        hub.vault_resolver().resolve("missing".to_owned()),
        Err(VaultError::UnknownVault { .. })
    ));

    hub.shutdown().await;
    phone.shutdown().await;
}
