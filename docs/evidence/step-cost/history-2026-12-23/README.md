# Step time against history length (2026-12-23 UTC)

Three release-profile runs of 1,200 steps with the
[`step_history_probe`](../../../../crates/coglet-runtime/examples/step_history_probe.rs)
example, source commit `e0052bd12ec2ba7104a23b7b6a069ebb72000fa6`. This is not
the frozen phase-1 probe. That contract (20 warmup + 100 measured) is unchanged,
and these `step-history-v1` rows are not input to its reporter.

**Step time grew with history in all three runs, with one sharp drop at step 722
and growth again after it.** The rise is noisy, not strictly monotonic. All
three runs exited 0, with all 1,200 effects checked and durable reopen and fresh
WAMR replay passing.

## Results

Median `step_ns` in milliseconds per step range (zero-based, inclusive). WAL
size is at the last step of the range in run 1; the other runs differ by less
than 0.1 MB at the end.

| Steps | r1 | r2 | r3 | WAL (MB) |
| --- | ---: | ---: | ---: | ---: |
| 0-99 | 17.0 | 16.2 | 25.0 | 33 |
| 100-199 | 40.0 | 30.4 | 38.7 | 123 |
| 200-299 | 59.4 | 46.8 | 54.2 | 271 |
| 300-399 | 59.1 | 61.0 | 69.5 | 477 |
| 400-499 | 103.5 | 71.2 | 75.5 | 740 |
| 500-599 | 122.3 | 81.2 | 119.9 | 1061 |
| 600-699 | 104.5 | 89.1 | 130.8 | 1440 |
| 700-721 | 159.6 | 123.6 | 145.4 | 1531 |
| 722-799 | 60.9 | 57.7 | 87.4 | 1531 |
| 800-899 | 63.7 | 66.1 | 100.8 | 1533 |
| 900-999 | 66.5 | 77.1 | 120.6 | 1534 |
| 1000-1099 | 88.6 | 88.8 | 135.2 | 1535 |
| 1100-1199 | 82.8 | 88.4 | 139.1 | 1536 |

- **The drop.** In all three runs the WAL append per step falls from about 4 MB
  to about 11 KB at step 722. This matches `MIN_DELTA` (1 MiB) in
  [`journal_delta.rs`](../../../../crates/coglet-runtime/src/journal_delta.rs):
  below it each frame carries the whole state, above it a delta. The inference
  from WAL sizes and that constant is that the state reached 1 MiB; state size
  was not measured directly.
- **Growth after the drop.** Step time still rose between steps 722 and 1199
  while bytes appended per step stayed flat. So bytes written per step do not
  explain all of the growth. Work that scales with the size of the retained
  state is a hypothesis, not isolated here.
- **Pacing.** Once a step exceeds its 100 ms slot the probe runs back to back.
  Steps over 100 ms: 322, 78 and 525 of 1,200 (maximum 654, 148 and 180 ms).
- **Reopen.** Reopening the 1.5 GB WAL took 41.6, 36.6 and 35.9 s. Replaying the
  1,200 records took 1.9, 1.8 and 1.8 s. One measurement per run.

## Which part of the step

The probe splits each step at public API boundaries. Median milliseconds:

| Run, steps | enqueue | before guest | guest | after guest | dispatch |
| --- | ---: | ---: | ---: | ---: | ---: |
| r1, 0-99 | 4.7 | 4.2 | 0.3 | 3.9 | 3.6 |
| r1, 600-699 | 23.7 | 30.7 | 0.3 | 24.5 | 24.8 |
| r1, 1100-1199 | 17.4 | 29.0 | 0.3 | 17.6 | 18.8 |
| r2, 0-99 | 4.2 | 4.0 | 0.4 | 3.8 | 3.9 |
| r2, 600-699 | 20.5 | 26.5 | 0.3 | 20.1 | 21.3 |
| r2, 1100-1199 | 19.2 | 29.3 | 0.4 | 19.3 | 19.8 |
| r3, 0-99 | 6.0 | 6.0 | 0.3 | 5.9 | 5.8 |
| r3, 600-699 | 30.4 | 38.2 | 0.3 | 31.5 | 32.0 |
| r3, 1100-1199 | 30.2 | 45.0 | 0.4 | 30.3 | 31.6 |

Guest execution stayed at 0.3 to 0.4 ms. The growth is in the four host-side
parts: `enqueue`, `run_next` before and after the guest, and `prepare_dispatch`.
These APIs do not separate cloning, serialization, hashing, write and sync
within a part.

## Hosts

Unreserved containers on virtualized Linux x86_64, Intel Xeon Platinum 8488C,
16 CPUs, about 62 GiB RAM, scratch WAL on the container's overlay root.

| Run | Nodename | Kernel | 1-minute load before / after | Record |
| --- | --- | --- | --- | --- |
| r1 | `fef0c8582470` | 6.18.65 | 9.40 / 9.14 | [host](data/r1-1200.host.txt) |
| r2 | `fef0c8582470` | 6.18.65 | 7.18 / 1.61 | [host](data/r2-1200.host.txt) |
| r3 | `b44c6987962e` | 6.18.57 | 5.03 / 7.93 | [host](data/r3-1200.host.txt) |

Load was high and uneven, so absolute times and differences between runs are not
a capacity claim.

## Commands

[`build.sh`](build.sh), run from a clean checkout of the source commit at
`/tmp/src`, sets up the toolchain (rustc and cargo 1.100.0, conda-forge gcc
16.2.0, cmake 4.5.1) and runs:

```sh
cargo build --release --locked -p coglet-runtime --features native-engine --example step_history_probe
```

Each run was `bash run.sh rN-1200 1200` with [`run.sh`](run.sh), which runs:

```sh
step_history_probe out/rN-1200.jsonl 1200
```

The binary's SHA256 was
`0ce91916b6ee04c1699c4d530f9f0e81ee09dc9d92323d1c5dd85bc315b31be9`. A second
build from a fresh clone of the source commit in another container produced the
same hash, with `git status --porcelain` empty. The binary is not committed.
Raw rows and stderr are in [`data/`](data/).

## Limits

- One synthetic coglet, one WAMR guest, at most 1,200 steps.
- Like the phase-1 probe, it never returns dispatch receipts, so every dispatch
  stays outstanding and retained. A coglet whose actions complete may grow
  differently; that was not measured.
- Nothing here tests snapshot start, another engine or another rate.
