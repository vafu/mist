---
title: 2.2 StartupError taxonomy and classification
tags:
- kind/task
- priority/medium
- status/todo
---
2.2 Scope: One shared startup error type with accurate classification; remove FFI's re-declared StartupError.

Work:
- Move StartupError into the SDK/facade contract; derive UniFFI error under the ffi feature.
- Map storage/secret/executor/bind/extension failures without collapsing detail.
- Add Extension { name, reason } variant for extension construction/attach failures.
- Include the failing extension's name/id in attach errors.

Decisions needed:
- D2.2a Variant set: Storage, Secret, Bind, Extension { name, reason }, Executor? Keep/remove Executor given 1.4 removes global executors; are Connect/Accept distinct or folded into Bind?
- D2.2b Source shape: flat { name, reason: String } (UniFFI-friendly) vs nested typed error? Recommendation: flat reason string.
- D2.2c Secret classification: map SecretStoreError to a dedicated Secret variant vs fold into Storage (current WIP folds into Storage)?
- D2.2d UniFFI ownership: SDK exports StartupError (mist-sdk ffi namespace) vs facade crate owns the exported error; impact on existing Kotlin catch sites.

Deliverable: shared error type + mapping + tests; FFI duplicate StartupError removed.