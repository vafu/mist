---
title: 1.7 Android Keystore secret store (separate)
tags:
- kind/task
- priority/medium
- status/todo
---
1.7 Scope: Platform secret wiring for FFI/mobile (split from 1.2).
- Android Keystore-backed SecretStore path (Kotlin AES-GCM wrap + UniFFI SecretStore callback) or platform-secrets wiring on FFI entry points; keep SQLite fallback.
- Was originally review finding part of nfmv; user decision (m03548): do separately as 1.7.
- Related old task r6tx (Android Keystore SecretStore, low).
Deliverable: TBD in this subtask.