---
title: 4.2 Blob/replica seam behind narrow trait
tags:
- kind/task
- priority/medium
- status/done
---
4.2 Scope: Remove BlobService::store() -> iroh_blobs::api::Store leak and abstract the blob/replica seam.

Work:
- Identify exactly what VaultExtension needs from blobs (iroh-replica::IrohNode::new(endpoint, store, dir)).
- Expose a narrow contract or move node creation behind the blob extension.
- Keep BlobService public operations (import/download/export/authorize/release/ticket/shutdown) transport-agnostic.

Decisions needed:
- D4.2a Contract shape: replace store() with an opaque IrohBlobStoreHandle/ReplicaStore trait, or add BlobService::create_replica_node(...)/replica_node_factory() so vault never touches Store? Recommendation: factory/narrow handle owned by blobs extension.
- D4.2b Ownership: should iroh-replica node creation live in mist-ext-blobs or mist-ext-vault, and how does vault get the node without the blob-store type?
- D4.2c Transport-bound boundary: if 4.1 keeps an iroh feature/crate, does BlobService expose iroh types only under that feature or never?
- D4.2d Test seam: fake blob/replica implementation for vault tests vs integration tests on real iroh.

Deliverable: vault no longer imports/uses iroh_blobs::api::Store directly; check/tests clean.

## Progress (2026-12-21)

- Replaced `BlobService::store() -> iroh_blobs::api::Store` with `open_replica_node(endpoint, docs_directory) -> Arc<dyn ReplicaNode>`; added the narrow `ReplicaNode` trait (`alpns`, `accept`, `create_vault`, `open_vault`, `join_vault`, `shutdown`) implemented inside `mist-ext-blobs`.
- `mist-ext-vault` now calls the replica seam and no longer depends on `iroh-blobs`/store internals.
- Verified workspace check/clippy/test.
