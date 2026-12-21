---
title: 3.3 Custom extension registration and provider/inbox/platform config injection
tags:
- kind/task
- priority/medium
- status/done
---
3.3 Scope: Allow custom extensions and per-integration hook injection without constructor explosion.

Work:
- Rust facade: register arbitrary Arc<dyn Extension> (already via factory) and retrieve services.
- Provide hooks for media provider/handler, files inbox, platform secrets config, and state dirs.
- Decide FFI-level custom extension support (callback/foreign trait) or Rust-only.

Decisions needed:
- D3.3a Custom extension from FFI/Android: expose UniFFI callback interfaces for Extension/ChannelHandler/ProtocolHandler (requires transport abstraction from 4.1!) vs custom plugins only from Rust facade and FFI only built-ins? Recommendation: Rust-only custom extensions for now, built-in selection in FFI.
- D3.3b Media injection: replace createMistConnectWithMedia with provider/handler fields in bundle config; how many hooks should config support?
- D3.3c Inbox config: Option<String> path in bundle config (None = no inbox); default for FFI vs Linux.
- D3.3d Secrets config: bundle takes secret store/platform flag from AppConfig/secret namespace (coordinates 1.1/1.2/1.7); who invokes platform_secrets?

Deliverable: config struct + wiring + docs.

## Progress (2026-12-21)

- Extended `BundleOptions` with `custom_extensions: Vec<Arc<dyn Extension>>`; FFI hooks cover plugin selection, files inbox, platform secrets, media command handler, and injectable secret store via `create_mist_connect_with_options`.
- Documented that custom extensions/media providers are Rust facade/bundle features; FFI exposes built-ins only (no UniFFI extension callback).
- Verified workspace check/clippy/test.
