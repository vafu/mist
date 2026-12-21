---
title: 1.6 Update call sites and docs
tags:
- kind/task
- priority/medium
- status/done
---
1.6 Scope: Update call sites and docs.
- Mobile Kotlin (MistRuntimeService.kt + KMP MistController if needed) build AppConfig.
- Docs: README.md, docs/architecture.md, docs/sdk-split.md, docs/sync-architecture.md, mist-connect/mobile/README.md.
Deliverable: consistent docs/call sites; grep no stale createMistConnect(storageDirectory, deviceInfo).

## Progress (2026-12-21)

- Updated Android `MistRuntimeService` to build `AppConfig` (`io.github.vafu.mist`, private `filesDir/mist`) and call `createMistConnectWithMedia(config, deviceInfo, handler)`. Updated Kotlin imports to the `io.github.vafu.mist.sdk` namespace; Gradle/UniFFI config includes `uniffi-sdk.toml`.
- Updated docs: `README.md`, `docs/architecture.md`, `docs/sdk-split.md`, `docs/sync-architecture.md`, `mist-connect/mobile/README.md` for AppConfig, SecretStore, extension layout, and removed global executors/capabilities.
- Verified workspace Rust check/clippy/test; Android Gradle build not run in this environment.
