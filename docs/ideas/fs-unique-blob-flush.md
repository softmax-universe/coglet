---
status: idea
priority: medium
issue: 843
source: "scout:t_1db7bd7fe8bf47f9 at 37d41176182b3c9f262d07644afb9c46926542ac"
created: 2026-12-14
---

# Validate each unique CAS blob once per checkpoint flush

- Tracking: [#843](https://github.com/softmax-universe/coglet/issues/843)
- Status: measured candidate only; no implementation or speedup claim.

## Problem / Motivation

At inspected main `37d41176182b3c9f262d07644afb9c46926542ac`,
`crates/coglet-fs/src/disk.rs:144-150` walks every path's Blob. Identical contents
share one persisted filename, but every alias rereads that full file. First
flush even rereads the blob just written by the same locked call. This is
avoidable per-path disk I/O, not a demonstrated correctness failure.

The retained [public-API probe](../../.repopt/notes/fs-alias-io-probe.rs) links
against the unmodified crate. Each payload is 1 MiB, with either 1 or 64 distinct
`/data/alias-NNN` paths. Separate processes perform initial flush, repeat flush
with the expected tree ID, and recover. `strace -qq -e trace=openat` counted only
read-only opens under the private store's `blobs/` directory:

| Paths | Initial flush | Repeat flush | Recover | Persisted blobs |
| --- | --- | --- | --- | --- |
| 1 | 0 | 1 | 1 | 1 |
| 64 | 63 | 64 | 64 | 1 |

All six processes exited 0; recovery asserted exact bytes, path count and tree
identity. Source uses `fs::read` for each counted read-open. The 64-path repeat
therefore reads 64 MiB to validate one 1 MiB object. No production alias-frequency
or end-to-end latency benefit is established. Recovery repeats the same work at
`disk.rs:91-101`, but is deferred to keep this slice bounded.

## Proposed Design

Suggested mechanism: in `flush_locked`, keep a call-local map of successfully
validated/published blob hashes to borrowed snapshot bytes. For a later alias,
compare bytes against that entry and skip disk existence/read checks only when
equal. Insert only after the first object's validation/publication succeeds.
This reduces redundant disk reads, not the per-alias byte comparisons required
to preserve existing collision/corruption behavior.

Required invariant: preserve expected-current CAS, LOCK ownership, first-object
corruption refusal, exact snapshot/tree identities, directory syncs, hook order
and uncertain-commit semantics. Never reuse validation across calls. The store
already declares a private runtime-owned directory with no hostile host writers
(`disk.rs:27-29`); no new exclusion/fencing subsystem is needed.

Touch-set: `crates/coglet-fs/src/disk.rs` and focused persistence tests only.

## What Not to Take / Non-Goals

No changes to `lib.rs` positional writes (owned by `t_90b5dab2cfdb4b8b`, PR #832),
recovery sharing/caches, hash format, security/ABI/spec, locks, manifests,
workflows, runtime budget policy or live devices. Do not skip validation merely
because a blob exists, or keep a process-global validated set.

## Acceptance Criteria

- [ ] Add repeated-content persistence regression before implementation: distinct paths,
  one object, exact round-trip bytes/tree identity, CAS conflict unchanged.
- [ ] Corrupt the shared persisted blob between calls; both flush and recover must
  still reject it. Existing crash-point and concurrent-CAS tests remain green.
- [ ] Rerun the retained probe under `strace`: for 64 aliases initial flush has zero
  blob read-opens and repeat flush one; 1-path controls stay 0/1. This is the
  bounded-work regression; a functional dedup count alone cannot detect it.
- [ ] `cargo test --locked -p coglet-fs` passes using a private disposable target.
  Scout baseline: 32 passed, 1 intentionally ignored subprocess helper, 0 failed.
- [ ] Preserve publication hooks and failures at every existing crash point.

## Deduplication & Evidence Limits

Searched all `docs/ideas/` and `docs/specs/` statuses for `coglet-fs`, `DiskStore`,
blob deduplication and `tree_from_ids`: no existing candidate. Read the broader
[per-step cost idea](per-step-cost-and-snapshot-start.md): it measures runtime
budgets, not this checkpoint-validation loop. Inspected fs path history and
merged PRs #44, #184 and #216: the latter caches immutable Git object identities,
not disk validation. Open PR #832 owns positional writes and is excluded.

Live `repopt loops --view coglet --json` showed this scout and the positional-write
owner as the filesystem-titled active/queued cards; the response warns rows may
be truncated, so this is not an exhaustive ownership census. `cross_task` listing
was unavailable (retired replica transport, reported to harness). Before a builder
claims #843, refresh lane touch-sets and open PR paths. No duplicate ownership or
implementation is authorized by this proposal.
