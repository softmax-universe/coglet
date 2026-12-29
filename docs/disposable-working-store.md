# Disposable working stores

`RuntimeService::open_disposable(frames, setup, capacity, catalog)` is an
explicit trusted-host opt-in, not a durability setting on a device or daemon.
`None` bootstraps once. `Some(Arc<[u8]>)` admits an existing complete WAL stream
without serializing a fresh bootstrap. The stream is **not** the exported ABI
journal. Admission shares the physical-frame decoder with file recovery, then
runs ordinary service setup, catalog, state and historical-record validation.
Incomplete frames, bad chains and incompatible setup are refused. No repair,
WAL file, spill file, directory creation or sync occurs in this backend.

`export_store_frames(writer)` writes the retained exact length-prefixed WAL
bytes. `take_store_frames()` transfers shared immutable byte buffers without
copying; after transfer export contains only later appends. It does not discard
committed runtime state, records, pending outcomes, timers or dispatch identity.
The host must keep a complete prefix in its own store: concatenating the taken
buffers in order recreates the ordinary WAL. Adopted bytes are never re-encoded;
new frames use the same encoder and format as the default backend. Existing
`export_journal` remains the distinct ABI record export.

## Publication and crash safety

This backend alone is deliberately NOT crash safe. A successful runtime commit
means volatile working-state publication, not persistence. It is only suitable
when a host already owns a durable input journal and an atomic external commit
protocol. The host must:

1. Keep accepted inputs durable before acknowledging the sender.
2. Capture new exact frames along with the proposed host state/effects.
3. Commit those bytes to its durable store before releasing **any** effect.
4. On failed or ambiguous publication, discard the working runtime and adopt
   the last authoritative committed prefix; reconcile effects by identity.

The eliminated bootstrap file write/sync is replaced by the host's first
external commit. Adoption eliminates rewriting and syncing the entire recovered
prefix: those bytes already belong to the host's authoritative store. Each
eliminated step/metadata write/sync is replaced by the corresponding external
commit before effect release. Process death before that commit loses only a
speculative attempt; durable inputs must be replayed. Death after it recovers
that prefix, not the speculative working object. Frame handoff is NOT an ACK,
an effect-release gate, or proof that external persistence succeeded.

Default constructors and device paths remain file-backed, with their original
file locks, tail repair, write/sync ordering and poisoning on ambiguous I/O.
No existing constructor silently selects this backend. Hosts must separately
qualify kill/outage/reload ordering before opting in; merging this library API
does not opt in a downstream application.

## Memory

Drain frames into the host commit rather than retaining a second full bootstrap
encoding per loaded guest. The runtime still needs its current typed state,
committed JSON state and compact ABI history. Disposable history is in memory
(no scratch spill), so bound the lifetime with checkpoints in the external
store. `disposable_memory` measures counting-allocator live heap for 100 loaded
1 MiB-code fixtures after frame handoff; it is not guest-engine heap or RSS and
is not a capacity qualification for any particular host. Run the downstream
load/20-step/reload bytes-plus-memory regression before selecting a host limit.
