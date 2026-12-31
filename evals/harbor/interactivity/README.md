# Harbor interactivity probes

Three credential-free, offline tasks for the project-agnostic `cogent-bench`
runner. No changes to that runner are required. Node 22, Bash and the repository's
Rust toolchain are prerequisites. Build once **before** running verifiers (cold
compilation is not part of their 60-second execution budget):

```sh
cargo build --locked --manifest-path evals/harbor/interactivity/driver/Cargo.toml
cargo test --quiet --locked --manifest-path evals/harbor/interactivity/driver/Cargo.toml
node --test evals/harbor/interactivity/grade.test.mjs
# From a sibling cogent-bench checkout:
node bin/cogent-bench.mjs validate --library ../coglet/evals/harbor/interactivity
node bin/cogent-bench.mjs run --library ../coglet/evals/harbor/interactivity --executor local --no-cache --cogent-version YOUR_COMMIT
```

The verifier requires the prebuilt `driver/target/debug/coglet-interactivity-evals`.
A missing binary/build failure is a failed task, never a success. This first
library targets local execution; staging a platform-specific binary for CAOS is
not supported. `digest_deps` includes the driver, production modules and contracts;
use `--no-cache` when measuring responsiveness on a different machine.

## What is exercised

- **turn-latency-and-ack:** twenty actual offline Face turns. Production
  `TurnLatency` records admission and first speech output, and produces rolling
  nearest-rank p50/p95 snapshots. Budgets: 250 ms ack, 1000 ms first reply.
  A score is `min(1, budget / max(1, p95))`; missing samples score zero.
  Timing values vary with host load; scripted events and grading are fixed.
- **barge-in-heard-honesty:** a scripted adapter aligns `Hello` to 1000 ms and
  ` world UNHEARD` to 3000 ms; stop at 1200 ms. The production runtime heard
  collector persists canonical CBOR bytes, which are decoded and checked for
  exactly `Hello`, stopped state, and rejection of late playback advancement.
  The adapter is simulated: this does not qualify hardware alignment or a live
  authenticated `speech.heard` read.
- **async-background-survival:** the actual Face guest admits an opted-in
  detached ask only after router admission, then processes two follow-up turns,
  a barge-in, scripted router replies through its own inbox, and a duplicate
  completion at logical 10 seconds. Checks retained binding, immediate speech
  output, no cancellation, one admission receipt and exactly one session-bound
  `interaction.inject_context`. The executor, realtime provider and router are
  fixtures; no real 10-second service or provider latency is claimed.

The driver compiles the production leaf latency/heard modules by path rather
than maintaining copies or linking device/network/WAMR code. It calls the real
`coglet_face::wake` against an atomic in-memory Host overlay. Its Rust tests also
run the imported leaf modules' own regression tests. Changes to those files are
therefore included in the library dependency digest.

Each verifier writes `reward.json` and raw `evidence.json` under
`$HARBOR_VERIFIER_LOG_DIR`. `reward` is the worst component, and every
`subRewards` value is a finite number in `[0, 1]`. Milliseconds are only in
`reason`/evidence, never in normalized scores. Evidence stays a local task log,
not a published replay/video artifact; no ingest/upload service is used.

These are deterministic offline regression scenarios, **not** native audio,
provider, live-router, authenticated export or end-to-end deployment proofs.
The remaining proactive audio/video tasks in the idea document are not included.
