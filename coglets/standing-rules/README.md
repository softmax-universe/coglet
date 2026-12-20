# Opt-in standing-rules guest

Standalone ABI 1.0 reference guest; nothing installs or enables it automatically.
It wraps the existing SDK `WatchesLoop`, not the existing Fast Loop guest, Arc,
decision streams, or FSF. SDK code owns expression evaluation, watch edges,
law precedence, rearming, program cursors, async replies, and reason journals.

## Run locally

From the repository root (Rust, `wasm32-wasip1`, Python 3.11+, C/C++/CMake and curl required):

```sh
export CARGO_TARGET_DIR="$PWD/coglets/standing-rules/target/native"
cargo test --locked --manifest-path coglets/standing-rules/Cargo.toml --test native
bash coglets/standing-rules/tests/replay.sh
python3 scripts/check_structure.py
```

Replay compiles the real guest, applies the existing R3 transform, then compares
every file byte, staged effect and SHA-256 digest across two fresh-instance runs
on each of WAMR and Wasmtime. It imports the existing restricted WASI overlay by
path; it does not emulate the guest or copy that overlay. No provider is called.
The runner uses the root lock's dependency pins, resolving only its local package
graph offline into a disposable manifest/lock under `target/replay-runner`.
Its engine-inclusive lock alone is 1,498 lines; keeping that generated lock out
of source permits the complete working slice to stay below 1,500 added lines.
The guest has its own checked-in lock. If offline dependencies are missing, fetch
the root workspace dependencies first; do not silently update its pins.
The runner asserts that every registry version/checksum belongs to the root lock.

Acceptance tests: `pinned_law_emits_without_llm_and_blocks_plan_action`,
`watch_edge_stages_once_with_recorded_reason`,
`inbox_cannot_remove_or_shadow_pinned_rule`,
`times_rearm_and_pending_program_survive_fresh_instances`,
`watch_text_reply_executes_only_installed_action`,
`malformed_or_uninstalled_text_plan_emits_no_action`, and
`normalized_watch_prompt_replays_to_same_files_effects_and_digest`.

## Install explicitly

Use `installed.example.json` as `/code/standing-rules.json` in the runtime's
read-only installed overlay and the matching `manifest.json`. Compile with:

```sh
cargo rustc --locked --manifest-path coglets/standing-rules/Cargo.toml --lib \
  --release --target wasm32-wasip1 -- -C link-arg=--max-memory=16777216
```

Publish through the normal R3 transform/admission path, never raw bypasses.
Example `fixture.*` names require an isolated installed test catalog and actual
host grants; they are not production operations. Replace identity, authenticated
observer/writer/gateway pins, route, manifest and operation bindings together.
Neither `/code` capability names nor model output grants authority: the runtime
must still authorize every emitted action and `llm.complete` request. No endpoint,
credential, dynamic kernel, raw network or wall clock is exposed to the guest.

The runtime delivers `fixture.state` payloads such as
`{"danger":true,"edge":false}` from the installed observer. A law runs before
any plan action and needs no LLM. A watch edge stages `llm.complete` with its SDK
`watch:<name>` reason; repeated levels do not restage. Gateway replies use the
ordinary authenticated `llm.reply` inbox path. Requests use one `prompt` string,
with bounded descriptive rule context appended by the SDK. A successful `output.text`
contains at most 8 KiB of JSON for one `{"verb":"Act","capability":"fixture.plan","args":{}}`; it is validated
against installed bindings and consumed on one observation. Direct Step output
fixtures remain supported. Malformed JSON, fences, unknown fields, rule changes
and uninstalled actions are rejected; no executable law programs or arguments
are included in SDK law summaries. No fallback action
or unsolicited planning runs without a watch. Missing kernel calls fail closed.

## Installed spatial relations

An optional `"kernels":["distanceSquared","isNear","isApproaching"]` field in
`/code/standing-rules.json` enables only the named, read-only relations. Omission
or `[]` preserves legacy behavior: every relation call fails closed. Unknown or
duplicate installed names reject installation. No dynamic code or host reads run.

Use SDK `Call` expressions with these exact names and argument order:

- `distanceSquared(a,b)` returns the integer sum of squared coordinate differences.
- `isNear(a,b,radius)` returns whether squared distance is at most `radius²`
  (inclusive); radius must be a nonnegative signed integer.
- `isApproaching(a,b,previous_a,previous_b)` returns whether the current squared
  distance is strictly less than the previous squared distance. All four points
  must come from recorded observations/expressions; there is no hidden previous
  sample, velocity estimate, wall clock or adapter lookup.

Points are exactly three-element arrays of signed 64-bit integers `[x,y,z]`.
Every subtraction, multiplication and sum must fit signed 64-bit arithmetic;
malformed shapes, floats, unsigned out-of-range values and overflow fail closed,
not saturate. Each call prepays 3 budget units for the bounded registry lookup,
then 64 units before inspecting argument shapes or doing arithmetic (in addition
to SDK expression/argument evaluation costs). Insufficient budget also fails
closed. Existing watch-edge, law precedence, grants and replay semantics apply.
These functions do not install or integrate Arc.

Writable rule steps arrive only as canonical runtime-owned inbox rows with
event kind `standing.rules`, authenticated sender equal to `writer`, and payload
equal to one SDK `Watch`, `Unwatch`, `Law` or `Unlaw` step. Announce the row via
the ordinary target-sourced `runtime.inbox` wake. Direct routed mutation events,
foreign senders, unknown fields, direct `Act`, pinned removal and same/cross-kind
shadowing are rejected. SDK writable-verb grants must also be installed. This
bounded reference accepts action-only law programs (1–8 steps), not recursively
self-modifying programs. Model replies cannot change rules or bindings.

Limits: installed bytes and each state file 64 KiB; installed rules 16 total;
actions 16; expression 4 KiB; action args 4 KiB; observation 8 KiB; events and
announced inbox rows 32 per wake; writable maps and memory maps 32 entries each.
The SDK planner inbox retains its existing 1 MiB lifetime bound; this reference
does not claim an unbounded service. Oversized/malformed installation, state or
inbox aborts the transactional wake, not a partial commit. At capacity an operator
must reconcile/reprovision; never truncate runtime history to bypass the bound.
State and inbox cursors persist only in ordinary `/data` files; each wake loads
them anew. Host rejection aborts action staging; no receipt implies actuation.
Watch/law reasons use the ordinary structured log import. This proof covers
deterministic guest execution, not live gateway spend, physical actuation,
installer authorization or deployment qualification.
