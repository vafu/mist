---
title: '4.6 SDK contract tests: fake Host/connection, no-iroh, outbox'
tags:
- kind/task
- priority/medium
- status/done
---
4.6 Scope: Tests proving SDK traits can be implemented without iroh, plus outbox ordering/retry/bound tests.

Work:
- Add fake Host/ChannelHandler/ProtocolHandler/connection implementation in mist-sdk tests with no iroh dependency.
- Add a compile/dependency check that a transport-agnostic implementor depends only on the mist-sdk contract (and chosen feature/crate boundary).
- Outbox tests: FIFO ordering, retry/push_front, cancel by tag, bound behavior, and a regression test for the flush wakeup race.

Decisions needed:
- D4.6a How to prove iroh-free: separate minimal test crate whose Cargo.toml omits iroh/iroh-blobs vs feature-gated test in mist-sdk (default features off) plus cargo tree check.
- D4.6b Test utilities location: public mist-sdk-test test-support crate vs #[cfg(test)] internal; reusable by extensions/embedders?
- D4.6c Outbox test access: unit tests in mist-core/runtime/outbox.rs + integration through Host; do we need a deterministic connection fake for the flush race (loom?), or is a controlled mock enough?

Deliverable: fake Host test + outbox tests; documented command.

## Progress (2026-12-21)

- Added workspace crate `core/mist-sdk-contract-tests` depending on `mist-sdk` with `default-features = false`; implements fake `Host`, `DeviceManager`, `ChannelHandler`, and `Extension` without Iroh and tests typed channel errors/envelope availability. `cargo tree` confirms no `iroh` in its dependency graph.
- Outbox ordering, retry/requeue, bound, cancel, and flush wake-up race tests are covered in `core/mist-core/src/runtime/outbox.rs` (from 4.5).
- Verified workspace check/clippy (`-D warnings`)/test and `mist-sdk --no-default-features`.
