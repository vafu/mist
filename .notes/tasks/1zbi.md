---
title: '3.6 Composition tests: minimal core, subsets, custom extension'
tags:
- kind/task
- priority/medium
- status/done
---
3.6 Scope: Tests for minimal-core runtime, selective plugin subsets, and custom extension registration through facade/FFI.

Work:
- Test minimal core (no extensions) constructs and device endpoint works.
- Test selective combinations (e.g., blobs+files only) expose only requested services and attach only requested ALPNs/channels.
- Test custom Extension registration via Rust facade; FFI subset test if bindgen/build is available.
- Test duplicate/invalid composition errors map to Extension error.

Decisions needed:
- D3.6a Coverage boundary: Rust-side FFI-crate tests without generating Kotlin vs full mobile gradle/bindgen (environment lacks Android SDK/NDK?) — what runs here vs CI?
- D3.6b Fixtures: real local_only runtimes + temp dirs vs fake Host/extension; how to assert attached ALPNs/services (test-only registry snapshot or public introspection?).
- D3.6c Whether to add a uniffi-bindgen smoke check to tests.

Deliverable: passing tests; documented command.

## Progress (2026-12-21)

- Added `mist-bundle/tests/composition.rs`: minimal core (no extensions/services), selective blobs+files subset, dependent plugin auto-includes blobs, custom extension attach/shutdown, and duplicate id/channel/protocol rejection before bind.
- Added facade custom-extension registration test and FFI options-mapping/default-plugin unit tests; verified Android `:android:compileDebugKotlin` earlier for FFI API changes.
- Verified workspace check/clippy/test.
