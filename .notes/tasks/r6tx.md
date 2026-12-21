---
title: Android Keystore-backed SecretStore
tags:
- priority/low
- kind/task
- status/superseded
superseded_by: tasks/xt0z.md
stale_since: 2026-12-21
reason: Folded into the Mist isolation subtask 1.7 (Android Keystore secret store).
---
Android currently falls back to SqliteSecretStore (plaintext secrets table) because core/src/secrets/mod.rs platform_secret_store() only has a #[cfg(target_os = "linux")] branch and create_mist_app* in core/src/host.rs never enable platform secrets.

Goal: store the 32-byte Iroh device identity and per-vault VaultKeys in Android Keystore.

Approach:
- Kotlin SecretStore implementation: generate a non-exportable AES-GCM key in AndroidKeyStore (alias e.g. mist-secrets), wrap each 32-byte secret with AES-GCM, persist ciphertext+IV in app-private prefs/SQLite. Android Keystore keys cannot be exported, so raw 32-byte keys must be wrapped.
- Expose to Rust via UniFFI callback interface mirroring MediaCommandHandler (core/app-contract/src/media.rs), e.g. trait SecretStoreCallback { get/set/delete(String) }, plus Rust adapter implementing crate::secrets::SecretStore.
- Pass the callback through create_mist_app_with_media / a new factory variant and call platform_secrets() on mobile entry points.
- Keep SQLite fallback when Keystore unavailable.

Note: keys are non-exportable; EncryptedSharedPreferences (androidx.security.crypto) is deprecated — use AndroidKeyStore AES-GCM directly.