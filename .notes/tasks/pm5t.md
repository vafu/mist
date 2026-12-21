---
title: 1.1 AppConfig contract in mist-sdk
tags:
- kind/task
- priority/medium
- status/done
---
1.1 Scope: AppConfig contract in mist-sdk.
- Add AppConfig (UniFFI Record) in mist-sdk: explicit `app_id`, explicit `secret_namespace`, `state_directory`. DeviceInfo stays a separate param.
- MistFactory::new takes AppConfig + DeviceInfo; no hardcoded defaults in library code.
- Keep existing WIP platform_secrets/platform_secret_store/load_or_generate_identity.
- Add injectable `secrets(Arc<dyn SecretStore>)` seam for tests (1.5 option a).
Deliverable: config.rs + host.rs/builder.rs signatures + re-export in lib.rs; cargo check clean.

## Progress (2026-12-21)

- Implemented AppConfig (`app_id`, `secret_namespace`, `state_directory`) in `mist-sdk`; `SecretStore`/`SecretStoreError` moved into the SDK contract.
- `MistFactory::new(AppConfig, DeviceInfo)` creates state dir, opens `mist.sqlite3` there, stores app id in runtime; `platform_secrets()` uses `AppConfig.secret_namespace`; added `secrets(Arc<dyn SecretStore>)` injection seam.
- Builder loads/migrates/generates device identity through the configured `SecretStore`.
- Verified: `cargo check --workspace --all-targets --offline`, `cargo clippy --workspace --all-targets --all-features --offline`, `cargo test --workspace --all-features --offline` pass.
