# Step time against history length, host-side breakdown (2026-12-24 UTC)

Base commit `2c290abe5d0f227f6cfc409041864f44da2f4840`, release profile,
`step_history_probe` with the optional `receipts` argument added here. This is
not the frozen phase-1 probe.

## Findings

- **Growth is still there** on the base, both without receipts and with them
  (instrumented run: median step 25.4 ms at steps 0-99 and 79.8 ms at 600-699
  without; 37.9 ms and 80.5 ms with). So it does not come only from never
  returning receipts.
- **It is in the durable commit.** Each step commits the whole retained state
  several times (four without receipts, five with), and each commit converts,
  diffs, encodes, hashes, writes and copies it.
- **Largest growing item without receipts:** the frame hash step, which copied
  the whole frame, then encoded and digested the copy.

## Breakdown

Instrumented base binary, no receipts, 700 steps. Median milliseconds per call
in the first and last tenth of calls. `instrument.py` adds the timers to a
scratch checkout; they are not in the product.

| Operation | per step | first | last |
| --- | ---: | ---: | ---: |
| `wal.hash_encode` (copy, encode, digest) | 4 | 0.23 | 3.34 |
| `wal.frame_encode` | 4 | 0.13 | 2.04 |
| `wal.fsync` | 4 | 4.55 | 6.57 |
| `wal.cache_clone_and_drop` | 4 | 0.10 | 1.52 |
| `wal.state_delta` | 4 | 0.10 | 1.54 |
| `to_value` (enqueue, intent, step, dispatch) | 4 | 0.11-0.16 | 1.43-1.95 |
| `ServiceState` clone (enqueue, timers, begin, dispatch) | 4 | 0.05-0.13 | 0.78-0.81 |

With receipts the state passes `MIN_DELTA` sooner and frames become deltas. In
the last tenth `wal.hash_encode` and `wal.frame_encode` are then near zero and
`wal.state_delta` is the largest CPU item (3.32 ms per call, five per step).

## Change measured

No change to WAL bytes, formats, wire, ABI or `spec/`:

1. The frame hash encodes the frame in place instead of a copy of it.
2. A state value built only to be committed becomes the cached durable state
   instead of being copied into it.
3. A step with no due timer no longer clones the service state.

## Before and after

Median `step_ns` in milliseconds. Each row ran both binaries in one container,
so compare within a row only.

Three alternating pairs of 300 steps, host `5252b736e6ee`, steps 200-299:

| Pair | before | after |
| --- | ---: | ---: |
| 1 | 50.8 | 41.8 |
| 2 | 47.3 | 40.4 |
| 3 | 45.8 | 41.1 |

Longer pairs, no receipts:

| Host, order, steps | before | after |
| --- | ---: | ---: |
| `6314016a93cb`, before first, 200-299 | 55.1 | 50.3 |
| `6314016a93cb`, before first, 400-499 | 70.5 | 72.1 |
| `6314016a93cb`, before first, 500-599 | 90.7 | 88.2 |
| `e0ec12a147b8`, after first, 200-299 | 51.9 | 44.9 |
| `e0ec12a147b8`, after first, 400-499 | 63.9 | 59.2 |

**The gain is modest and growth remains.** It was 10 to 18% at steps 200-299 in
the three short pairs. In the longer pairs it ranged from -2 to 13%. The
load on these unreserved hosts moved a lot (1-minute average 2 to 17), so this
is not a capacity claim. The receipts pair (`419d31af3449`, 450 steps) was too
noisy to show a difference in either direction.

`state_hash` is equal between before and after at the same step in every pair,
and every run passed durable reopen and fresh replay.

## Remaining design choice

The rest of the growth comes from rewriting and re-encoding the whole retained
state at every commit. Removing it needs one of: bounding what the state retains
(dispatch history), incremental state capture instead of a diff over the whole
value, or fewer commits per step. Each changes retention, recovery or the WAL
format, so none is done here.

## Commands

Run from the root of a tree holding this change, with `build.sh`, `run.sh` and
`instrument.py` copied to `zz/`:

```sh
bash zz/build.sh before   # also: after, inst
bash zz/run.sh 700 inst inst:receipts
bash zz/run.sh 600 before after
TAG=-r2 bash zz/run.sh 500 after before
TAG=-r3 bash zz/run.sh 450 before:receipts after:receipts
TAG=-p bash zz/run.sh 300 before after after before before after
```

`build.sh` reuses the toolchain setup of `../history-2026-12-23/build.sh`
(rustc 1.100.0). Hosts: virtualized Linux x86_64, Xeon Platinum 8488C, 16 CPUs.
Binary SHA256 prefixes: before `20f4429b`, after `c6a27b28`, inst `4b9c6e62`.
The `host` and `source_commit` fields of the rows name the container and base
commit; the after binary is that commit plus this change. Raw rows are in
[`data/`](data/), gzipped (`gunzip -k data/*.jsonl.gz`), with the stderr of the
before and after runs. The two instrumented runs' stderr (42,723 lines of timer
output, summarized in the breakdown above) is left out for size; it is in this
branch's history at commit `38b1da1e23154af0a6bcd28eb285feeb6cdbe5c1`.
