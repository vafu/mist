---
title: Mist SDK hardening backlog (second review)
tags:
- priority/low
- status/todo
- kind/task
---
Deferred from the clean re-review of HEAD 12b9d98 after MVP gate fixes. Items: FFI wrapper cancellation/abort-on-drop; blobs default-features replica leak and non-blob deps; extension shutdown-time Host access; extension event streams Closed propagation; extension scheduled/lease caps and clipboard echo lease; files offer keying by source and bounds; post-download size enforcement/cancellable downloads; vault grant source/conflict/atomicity checks; export_unique atomic no-overwrite; inbound channel handler timeouts/cancellation; Android Keystore error mapping (provider/UnrecoverableKeyException); Linux Secret Service error mapping; forget_device outbox purge; Gradle inputs include ../iroh-replica; media-less FFI signature stability; docs/test coverage gaps (descriptor reserved/cross-collision tests, vault members, notification image-only, multi-lease auth, files identical content, outbox ALPN classification).