---
title: 'Vault sync: Mist integration'
tags:
- priority/low
- status/in-progress
- kind/task
- active/pi-01a28823-21cb-7167-b8a6-800499c83df2
- active/default
---
Integrate iroh-replica into Mist over the shared endpoint; add vault registry, key distribution over a dedicated ALPN, and OS keystore for device/vault secrets.
## Progress (2026-12-19)

- Integrated `iroh-replica` over the shared endpoint: `MistBuilder::bind()` starts `IrohNode` (docs in `<storage>/docs`), advertises `iroh_docs::ALPN`, `iroh_gossip::ALPN`, and `mist/vault/1` alongside `mist/1` + iroh-blobs; `Session::accept_connections()` dispatches docs/gossip to `NodeProtocols::accept`, vault grants to `accept_vault_grant`, and `Session::close()` shuts the node down.
- Added `core/src/vault.rs` (`IrohVaults` implementing `Vaults`: `create`, `list`, `members`, `grant`). Vault metadata/membership in SQLite (`vaults`, `vault_members`); vault keys in `SecretStore` under `vault-key:<vault_id>`; grants send `VaultGrant{vault_id,name,ticket,key,access}` over `mist/vault/1` to paired devices and wait for `VaultGrantAck`.
- Added `core/src/secrets/`: `SecretStore` trait, `SqliteSecretStore` fallback, Linux `SecretServiceStore` (Secret Service via `zbus-secret-service-keyring-store`, dedicated worker thread), `FallbackSecretStore`. `MistFactory::platform_secrets()` opts in (`mistd` uses it); `local_only()`/tests use SQLite. Legacy `local_identity` rows migrate to the OS store on startup.
- Added `core/tests/vaults.rs` (create/list/members/grant round trip across two paired runtimes, validation errors, restart persistence).
- Added local vault location resolution (`VaultResolver` trait in `mist-app-contract`: `resolve`, `bind`, `unbind` with `PathBuf` passed through UniFFI as `String`; `Vaults::create(name, path)` binds atomically; `MistApp::vault_resolver()`). Backed by SQLite `vault_locations` table (`vault_id PK ON DELETE CASCADE`, `path UNIQUE`) and `core/src/vault_resolver.rs` (`SqliteVaultResolver`, `canonical_directory` validation). Grants never set a location.
- Updated `docs/sync-architecture.md` to describe the landed integration and vault locations.

## Verification

- `cargo check --workspace --offline` — pass.
- `cargo clippy -p mist-core --offline --all-targets` — clean.
- `cargo test --workspace` — all suites pass (vaults 4, including resolver bind/resolve/unbind, PathInUse, InvalidPath, UnknownVault, grant-leaves-unplaced).
- `cargo clippy --all-targets -- -D warnings` — clean.
