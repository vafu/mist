---
title: 2.1 Facade crate placement and public runtime API
tags:
- kind/task
- priority/medium
- status/done
---
2.1 Scope: Decide where the stable runtime facade lives and expose the runtime construction API to embedding apps.

Findings addressed: consumers import mist_core::host::{MistFactory, MistRuntime}; the SDK contract crate alone is not enough to embed.

Work:
- Create/move a facade exposing MistFactory/builder/MistRuntime/StartupError (or SDK traits) to consumers.
- Make mist-core private: FFI/Linux/apps import only facade + mist-sdk + selected extensions.
- Keep extensions depending only on mist-sdk contract traits.

Decisions needed:
- D2.1a Placement: new thin `mist` facade crate (depends on mist-core + mist-sdk, avoids cycle) vs move builder/runtime API into `mist-sdk` and have core implement it. Recommendation: new `mist` facade crate — mist-sdk is the contract dependency of extensions and mist-core depends on mist-sdk, so re-exporting core types from mist-sdk would create a cycle.
- D2.1b Public surface: expose concrete MistRuntime + MistFactory or hide behind SDK traits (Runtime/RuntimeBuilder)? Which builder hooks stay public (custom_transport, address_lookup, local_only, platform_secrets, extension)?
- D2.1c Crate/package name and module paths (mist::host vs root re-export); does mist-sdk re-export anything from the facade?

Deliverable: facade crate/module + imports updated; cargo check clean; docs note the dependency rule.

## Progress (2026-12-21)

- Added `core/mist` facade crate exposing `MistFactory`, `MistRuntime`, `StartupError`, and the SDK contract re-exports; embedders depend on `mist` instead of `mist-core`.
- Public surface keeps the concrete runtime root plus builder hooks (`custom_transport`, `address_lookup`, `local_only`, `platform_secrets`, `secrets`, `secrets_with_fallback`, `extension`).
- Verified workspace check/clippy/test.
