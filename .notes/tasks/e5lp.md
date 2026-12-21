---
title: 3.1 Shared composition bundle + extension ownership/service lookup
tags:
- kind/task
- priority/medium
- status/done
---
3.1 Scope: Extract one reusable composition bundle used by FFI and Linux, remove duplicate concrete extension fields from MistConnect, and remove VaultExtension::into_handle ownership hack.

Work:
- Bundle constructs Blobs + feature extensions for a given config/state dir and attaches them; exposes service handles (notifications, clipboard, media, files, vaults, resolver) to embedders.
- Runtime remains sole owner of Arc<dyn Extension>; MistConnect and Linux App hold only service trait objects plus Arc<MistRuntime>.
- Decide how embedders obtain services: explicit services struct vs runtime generic lookup by extension id.

Decisions needed:
- D3.1a Location/name: module in the mist facade crate vs new mist-bundle crate vs mist-core? Recommendation: facade-level composition bundle (core stays feature-agnostic; extensions stay out of core).
- D3.1b Default bundle: keep a full six-extension bundle helper for current consumers plus minimal/selected variants; which directories (blobs, notifications, clipboard, docs, inbox) come from AppConfig.state_directory?
- D3.1c Service retrieval: explicit typed Services/handles returned by bundle vs MistRuntime::service::<T>()/id lookup; decide Rust API now since UniFFI must expose concrete trait objects.
- D3.1d Inbox default: FFI currently passes None for files inbox while Linux passes state/inbox; should the default bundle make inbox configurable/consistent?

Deliverable: shared bundle used by FFI+Linux; into_handle removed; check/tests clean.

## Progress (2026-12-21)

- Added `extensions/mist-bundle` (`mist-bundle`) with `PluginSelection`, `BundleOptions`, `Services`, and `MistBundle::create`: builds the runtime via the facade, composes selected extensions from AppConfig.state_directory, injects media provider/handler/secret-store/platform-secrets options, and returns service handles.
- FFI `MistConnect` and Linux `App` now use the shared bundle; duplicate `_*_ext` fields and `VaultExtension::into_handle` removed. Dependent plugins auto-include blobs.
- Verified workspace check/clippy/test.
