---
title: 1.7 Android Keystore secret store (separate)
tags:
- kind/task
- priority/medium
- status/done
---
1.7 Scope: Platform secret wiring for FFI/mobile (split from 1.2).
- Android Keystore-backed SecretStore path (Kotlin AES-GCM wrap + UniFFI SecretStore callback) or platform-secrets wiring on FFI entry points; keep SQLite fallback.
- Was originally review finding part of nfmv; user decision (m03548): do separately as 1.7.
- Related old task r6tx (Android Keystore SecretStore, low).
Deliverable: TBD in this subtask.

## Progress (2026-12-21)

- Exported `SecretStore` as a UniFFI callback interface (`SecretStoreError` as a UniFFI error) and added FFI constructors `create_mist_connect_with_secrets` / `create_mist_connect_with_media_and_secrets`.
- Added `MistFactory::secrets_with_fallback` wrapping an embedder primary store with SQLite; `FallbackSecretStore` migrates existing SQLite secrets into the primary store on read/write and deletes the fallback copy.
- Added Kotlin `AndroidSecretStore` (AndroidKeyStore AES-256-GCM wrap, ciphertext+IV in app-private SharedPreferences, namespace-scoped key alias), wired into `MistRuntimeService`.
- Added Rust tests for failing-primary fallback and SQLite→primary migration/deletion; verified `:android:compileDebugKotlin` (with ANDROID_HOME) and workspace check/clippy/test.
