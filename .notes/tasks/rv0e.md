---
title: 4.3 Split Host trait by domain; cache device manager; remove dead methods
tags:
- kind/task
- priority/medium
- status/done
---
4.3 Scope: Reduce the ~20-method Host god trait and clean up runtime host behavior.

Findings: Host mixes transport/KV/secrets/devices/executor; device_manager() builds a fresh Arc per call; send_immediate and secret_delete are unused; Executor error/spawn is runtime-specific.

Work:
- Decompose Host into focused traits or grouped accessors per domain, preserving object safety and extension ergonomics.
- Cache RuntimeDeviceManager in the runtime/RuntimeHost instead of allocating per call.
- Audit dead methods: wire or remove send_immediate, secret_delete; reconsider spawn/spawn_blocking and executor ownership (coordinates with 1.4).

Decisions needed:
- D4.3a Trait decomposition: separate traits (TransportHost, ChannelHost, KvHost, SecretHost, DeviceHost, ExecutorHost) with Host: ... supertraits vs one Host with grouped sub-objects (host.storage(), host.devices(), ...). Consider extension migration and Arc<dyn Host> object safety.
- D4.3b Extension impact: migrate all extensions, or provide a compatibility blanket impl?
- D4.3c Dead methods: remove send_immediate and secret_delete vs implement/use them (does vault cleanup need secret_delete?); keep HostError::Executor after 1.4?
- D4.3d Executor ownership: if the SDK knows nothing about runtimes (1.4), where do Host::spawn/spawn_blocking come from — injected Handle per runtime? Keep as Host methods backed by injected executor?

Deliverable: focused traits + cached manager + dead code removed/wired; tests/check clean.

## Progress (2026-12-21)

- Split `Host` into focused domain traits (`ChannelHost`, `KvHost`, `SecretHost`, `ExecutorHost`) with `Host` combining them plus identity/device/transport; core implements each trait separately.
- Removed unused `send_immediate`, `secret_delete`, and `HostError::Executor`; cached `RuntimeDeviceManager` in `RuntimeHost` so `Host::device_manager` returns a clone (verified with Arc pointer equality test).
- Documented per-runtime executor ownership (binding captures the Tokio handle) and verified transport-agnostic `mist-sdk --no-default-features` plus workspace check/clippy/test.
