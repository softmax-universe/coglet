# Durable state deltas

Required invariant: event admission, attempt fences, receiver receipts, exact
translated dispatch bytes, file state and any ABI record commit atomically under
the existing exclusive native WAL owner. Dispatch still follows successful fsync.
No history, product cache, identity or native reserve is reclaimed by this change.

## Encoding and recovery

The internal WAL is not the exported ABI journal. Bootstrap remains a full
`state` frame, retaining the original startup trust basis. For materialized states
of at least 1 MiB, the writer may substitute `state_delta_v2` for `state` when its
encoded size is less than half the full state. Other frames retain the full-state
layout. ABI step records from the same size are stored relative to their state
(`journal_delta_v2`), unless the delta would exceed the profile depth. A host can
lower the bound for its own service with `store_deltas_from`; raw-frame readers
that expect full states keep working on every journal written with the default.
A batch of admitted events is one boundary change to the inbox per event, each with
the whole file before and after. After `chain_boundary_changes`, when a state or a
record has several changes to one file, each is stored relative to the one before it
(`state_delta_v3`, `journal_delta_v3`), so the batch takes what it admits, not that
times its length. Other frames stay v2. This version reads both, whatever its setting.
Older ones refuse a journal with a v3 frame, and leave it as it is. So a host turns this
on once every runtime that may open its journals can read v3.
Each delta is covered by the ordinary frame checksum and its predecessor
hash, alongside the unchanged journal/database bytes and log-stream metadata.

A singleton array replaces a value. A map recursively edits an existing object;
an empty array removes an existing key. Arrays in state are replaced atomically.
Map keys are literal strings, including slash/tilde characters. Missing-key edits,
invalid shapes, absent predecessors, bad checksums and oversized reconstructed
states are errors. Recovery authenticates the physical frame before materializing
its state, then runs the same log-growth and record validation as full frames.
The 64 MiB physical transaction and materialized-state ceilings remain finite.

Existing complete full-state prefixes are read without rewriting. Torn-tail
repair, pending startup admission and read-only inspection retain their previous
semantics. Ordinary, database and prepared metadata-release commits share the
encoding. There are no sidecar blobs, replacement inodes or additional writers.
This reduces repetition of installed code and unchanged snapshots; it does not
bound lifetime immutable journal growth or make arbitrary histories fit any disk.

## Rollout and rollback

Suggested mechanism: build the reviewed/landed native-engine daemon and lifecycle
validator together using the existing release workflow's native ARMv7 inventory.
Use the same source revision for the EO1 host controller. Before a fresh finite
pilot, measure available storage above the unchanged native reserve and include
package/staging files, authority DB, WAL, logs and retirement headroom. Keep native
as sole physical writer; the pilot remains nonactuating until its own parity and
cutover gates pass. The product pilot owns private-device acceptance separately
from runtime storage tests.

Upgrade can open existing complete or recoverable full-state WALs, preserving
original install/receipt history. Once a delta is appended, old runtimes cannot
read that WAL: do not downgrade the binary on it, strip delta frames, truncate
history or reuse an old copy as a retry. Retain the upgraded reader for historical
inspection and recovery. A fresh isolated pilot root may use an older binary
only under its own unchanged identity/unknown-work/non-reuse rules; it is not a
rollback of a delta-bearing WAL.

## Named regression coverage

`journal::state_delta::tests` covers literal-key/type/deletion round trips,
legacy-to-delta-to-full history, stale prepared release rejection, torn delta
frames, original admission basis, read-only refusal, malformed deltas and chain
refusal without repair. Its EO1-sized storage-shape fixture preserves three copies
of a 1,016,314-byte artifact through 24 metadata commits and asserts total WAL
below the measured 93,948,437-byte free-space threshold. This is a deterministic
storage regression, not private-capture or on-device parity evidence.
