---
title: 'Mist isolation: per-app secret namespace + FFI platform secrets'
tags:
- active/pi-01a29791-f202-7472-87c9-14e5fcd5116c
- kind/task
- priority/medium
- status/done
---
Review finding 1 (mist-sdk review): FFI has no platform secret integration and no per-app secret namespace; Linux keyring/state/app identities are hardcoded.

Findings:
- `mist-connect/ffi/src/lib.rs` never calls `platform_secrets`; FFI consumers (Android, Sich) keep device identity and vault keys in plaintext SQLite `secrets` table. No FFI parameter for secret service namespace.
- `core/mist-core/src/secrets/linux.rs` + `mist-connect/linux/src/bin/mistd.rs`: keyring service namespace is env-only (`MIST_SECRET_SERVICE`, default `io.github.vafu.mist`), no builder config shared with ffi.
- Hardcoded app/process identities: state dir `$XDG_STATE_HOME/mist` (`mistd.rs:1374`, computed twice at `:348,422`), D-Bus `io.github.vafu.Mist*` (`linux/src/lib.rs:10-14`, literals in proxy attributes `:35-37`; `INTERFACE_NAME` unused), MPRIS `org.mpris.MediaPlayer2.mist[.*]` (`media/mpris.rs:18-19`, `media/publish.rs:16-17`), notification app name `"Mist CLI"` / `"Mist Linux"`, notification IDs `linux:{counter}`.
- Two process-global Tokio runtimes: unused `core/mist-sdk/src/executor.rs:9-22` (`BINDING_RUNTIME`, "mist-core") and `mist-connect/ffi/src/lib.rs:174-182` (`shared_runtime()`).

Goal: every embedding app configures its own secret namespace, state directory, and app identity through the SDK/builder; FFI exposes platform-secret configuration; no shared process-global runtime state.

Plan:
- Define an app configuration object (app id / secret-service namespace / state dir) in the SDK contract; make `MistFactory` and FFI constructors take it (no hardcoded defaults in library code).
- Call `platform_secrets(service)` on mobile/FFI entry points, with a Kotlin/Android Keystore-backed store path where available; keep SQLite fallback.
- Replace env-only/hardcoded Linux values in `mistd.rs` with the shared config; dedupe `state_directory()`; parameterize D-Bus/MPRIS/notification IDs.
- Remove or per-runtime the global executors (`mist-sdk::executor` and ffi `shared_runtime`).
- Tests: two runtimes with distinct app configs in one process keep distinct identities, secret namespaces, and state.
- [[tasks/pm5t]]
- [[tasks/035t]]
- [[tasks/vdap]]
- [[tasks/o2ra]]
- [[tasks/5fer]]
- [[tasks/nlw7]]
- [[tasks/xt0z]]

## Progress (2026-12-21)

- All subtasks 1.1–1.7 completed: AppConfig + SDK SecretStore contract, FFI AppConfig constructors, Linux AppConfig/identity centralization, removal of global executors, injected-store isolation tests, call-site/docs updates, and Android Keystore secret store with SQLite fallback/migration.
- Verified workspace check/clippy/test and Android `:android:compileDebugKotlin`.
