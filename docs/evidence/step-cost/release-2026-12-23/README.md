# Release-profile step-cost runs (2026-12-23 UTC)

Same probe and frozen 10 Hz contract as the [phase-1 evidence](../README.md):
20 warmup + 100 measured steps, one synthetic stateful WAMR coglet. Source
commit `6828418830fcc43157a4990fb729359a7386b176`, Cargo's
default `release` profile (the repository defines no release override).

All six runs exited 0. Each reported 120 effects checked, durable reopen and
fresh WAMR replay passed. **No run missed a 100 ms slot (0/100 in each).**

## Results

Times are milliseconds, rounded from the report JSON.

| Run | Step p50 | Step p99 | Step max | Event-to-effect p50 | p99 | max | Missed |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| [A1](set-a/run1.jsonl) ([report](set-a/run1.report.json)) | 32.768 | 40.460 | 40.608 | 32.885 | 40.602 | 40.860 | 0 |
| [A2](set-a/run2.jsonl) ([report](set-a/run2.report.json)) | 34.633 | 44.861 | 48.677 | 34.840 | 45.041 | 48.860 | 0 |
| [A3](set-a/run3.jsonl) ([report](set-a/run3.report.json)) | 31.958 | 38.765 | 39.205 | 32.107 | 39.010 | 39.450 | 0 |
| [B1](set-b/run1.jsonl) ([report](set-b/run1.report.json)) | 32.805 | 37.973 | 39.797 | 33.057 | 38.188 | 39.933 | 0 |
| [B2](set-b/run2.jsonl) ([report](set-b/run2.report.json)) | 32.938 | 40.631 | 40.845 | 33.116 | 40.817 | 41.018 | 0 |
| [B3](set-b/run3.jsonl) ([report](set-b/run3.report.json)) | 32.608 | 40.533 | 40.915 | 32.799 | 40.673 | 41.071 | 0 |

## Step time rose with step index

In all six runs, later steps were slower. Median step time (ms) by quarter of
the 100 measured samples, and the least-squares slope over them:

| Run | 1-25 | 26-50 | 51-75 | 76-100 | Slope (ms per step) |
| --- | ---: | ---: | ---: | ---: | ---: |
| A1 | 28.150 | 30.437 | 34.162 | 38.354 | 0.130 |
| A2 | 26.881 | 32.832 | 36.417 | 39.962 | 0.192 |
| A3 | 27.593 | 30.150 | 33.531 | 37.808 | 0.124 |
| B1 | 27.645 | 31.230 | 34.412 | 36.624 | 0.125 |
| B2 | 28.520 | 31.686 | 34.687 | 38.405 | 0.126 |
| B3 | 27.287 | 31.029 | 33.609 | 37.289 | 0.129 |

The p50, p99, max and 0/100 missed figures therefore apply only to this
120-step history (20 warmup + 100 measured). They are not a steady per-step
cost and say nothing about longer-running coglets. The cause was not isolated;
growth with accumulated journal or WAL history is an untested hypothesis.
Follow-up card `97889789ef7f4b039be94188870613b2` tracks measuring step time
against history length.

## Host and load

Both sets ran in unprivileged containers on virtualized Linux x86_64 (Intel
Xeon Platinum 8488C, 16 online CPUs, about 61 GiB RAM, no cgroup CPU quota).
Neither host was reserved. The name in each sample is the container nodename,
which identifies that run and not a durable machine.

- **Set A**, `f05402440b0e`, kernel 6.18.65 ([host record](set-a/host.txt)):
  one-minute load was 3.4 to 5.5 around the runs, so A1 started above the
  intended threshold of 4. `sed` and `awk` were missing, so CPU-busy values and
  the mount line are blank, and the load wait ran all 18 iterations.
- **Set B**, `ff229b36f50b`, kernel 6.18.57 ([host record](set-b/host.txt)):
  one-minute load before the three runs was 3.93, 2.81 and 2.12, and host CPU
  busy over the preceding 5 s was 5.0%, 24.3% and 2.3%. The 15-minute load
  was still about 8. Set B is the better-characterized set, not an isolated
  benchmark host.

The probe's scratch WAL was under `/tmp`. For set B, the host record shows the
container's overlay root; set A's mount line is blank. The backing storage and
its flush behavior were not characterized.

## Commands

[`build.sh`](build.sh) built the probe once, and both sets ran that binary
(binary SHA256
`b5230ad569fee19b9d1d4d76ff2498ed34f81d21501e38094b2b833ecc8127db`; the binary
is not committed). It was built in a separate container from the runs.
[SHA256SUMS](SHA256SUMS) covers the scripts, samples, reports, host records and
stderr files. The image has no Rust or C toolchain, so the script downloads
rustc/cargo 1.100.0 and the then-current conda-forge gcc and cmake (16.2.0 and
4.5.1 as observed at build time; the script does not pin them or micromamba),
and sets the dynamic linker and rpath for that image. The Cargo command was:

```sh
cargo build --release --locked -p coglet-runtime --features native-engine --example step_cost_probe
```

[`run-set-b.sh`](run-set-b.sh) is the script for set B. It runs the binary three
times and then the reporter on each output:

```sh
step_cost_probe --out runN.jsonl --warmup 20 --steps 100 --rate-hz 10
python3 -B -m tools.offline cost step runN.jsonl --json --expected-steps 100
```

Set A used an earlier version of that script, which is not committed. It
differed in using `awk` and
`sed` for the load wait, CPU-busy and mount lines. The image has no
`hostname`, so both supplied a shim that returns `uname -n`.

## Limits

- The `source_commit` field in the samples is `git rev-parse HEAD` of the
  checkout present at run time (for set B, the fresh clone made by the run
  script), not proof of what was compiled. The link from binary to source rests
  on `build.sh`, which checks out that commit. No build log is committed, the
  run script does not check the binary hash, and the committed files do not
  show that the build checkout was clean.
- These runs do not explain the earlier dev-profile run (step p50 118.644 ms,
  98/100 missed). Commit, host, load, toolchain and profile all differ.
- Internal phases are unavailable (`phases_ns` is empty).
- They say nothing about 60/120 Hz, concurrency, Face, interpreted guests or
  Wasmtime. A step of 32 ms is longer than the 16.667 ms slot at 60 Hz, but no
  60 Hz run was executed.
