---
title: Mist Zipline — optional KMP portable plugin runtime
tags:
- kind/task
- priority/medium
- status/done
---
From the Sich architecture handoff (2026-12-22): Mist Zipline is the optional KMP integration layer for portable plugin execution.

Responsibilities:
- Bundle transport integration through Mist, verification under host policy, loading, runtime lifecycle, and scoped service bridging.
- Depends on Mist and Zipline; knows nothing about Sich or Pi.
- Android target: Kotlin/JS plugin bundle inside Zipline/QuickJS hosted by Kotlin/JVM. Linux portable experiment: same signed headless bundle inside a compatible Kotlin host; Kotlin/Native is separate evidence.
- Use Zipline `bind`/`take` in both directions with scoped services: send, disposable subscription, granted host services; plugin handlers for peer identity/payload bytes. Keep coroutine channels behind service interfaces; no second JS RPC framework.
- Verify suspend calls and flow cancellation across the actual bridge. One QuickJS instance runs JS work serially; benchmark one instance/dedicated dispatcher per active plugin.
- Unloading cancels plugin work, detaches subscriptions, releases service handles, and prevents delayed callbacks into a replacement instance.
- Do not add Sich or Pi concepts; Mist Core must run without Mist Zipline.

## Progress (2026-12-23)

M0 slice implemented in Mist repo commit `2ac61a5`: `mist-ext-zipline` registers opaque `zipline` channel (8 MiB payload cap, bounded event stream) and `mist-kmp-ext-zipline` exposes attach/send/subscribe via KMP SDK. Mist core decodes no Sich/counter bytes. Bundle verification/loading and scoped service host for M0 live in Sich host-core for now; production generic Mist Zipline library extraction can follow after M0. Verified with Rust clippy/tests and real Android emulator↔Linux host Mist traffic. See Sich [[research/hbfc]].

## Event stream fix (2026-12-24)

`ZiplineEventService::next` previously called `resubscribe()` on every call, losing frames sent between calls (observed during Sich bundle/plugin handshake). Fixed in `a3f5d02` to retain a persistent broadcast receiver under an async mutex; rebuilt Android native `libmist_kmp.so` and verified Sich fixture/real Pi emulator flows.
