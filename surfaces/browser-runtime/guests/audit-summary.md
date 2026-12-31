# Parent audit reports

The canonical parent is `cogent.rs`, built by `../build.sh` with the `cogent`
feature into `cogent.wasm` (`manifests.json`). This control does not call a model,
create a conversation turn, collect telemetry, or generate a healthy baseline.
It carries a measured report from an already authorized owner/observer face.

## Prerequisites

The stored parent needs the new Wasm and its existing `/code/settings.json`;
the stored child needs the `coglet-cogent-opt` summary receiver. Source changes
alone update neither stored revision. The authorized installer retains delivery
responsibility. Nothing here deploys, restarts, changes ACLs or grants routing.
The existing host must authenticate `router.message`, admit `cogent.ask` from
the requesting face, and allow parent `router.send` to its existing child and
back to the face. Do not add a forwarding endpoint or synthesize direct events.

In the parent's settings, keep existing helpers and add the bounded control
configuration (synthetic paths only):

```json
{"helpers":{"/user/example/cogent/main/cogent-opt":"Optimizer"},"audit_summary":{"owner":"/user/example/cogent/main","target":"/user/example/cogent/main/cogent-opt","observers":["/user/example/runtimes/one/babybear"]}}
```

`owner` is the actual parent path, never a request field. `target` must be exactly
`owner + /cogent-opt` and already configured as a helper. At most eight exact
observer paths can invoke control; helper senders cannot. This narrows existing
host authorization, never expands it. The child settings must retain that exact
parent and existing `may_observe` rules. A mismatched parent deployment cannot
assert another parent's authority: host routing supplies its real sender path
and the consumer checks owner against its configured parent.

## Permitted invocation and response

From the existing authenticated face, send **kind `cogent.ask`** to the parent,
with this closed body, not natural-language `ask`, page content or helper text:

```json
{"number":1,"audit_report":{"measured_turns":4,"covered_sources":1,"unavailable_metrics":["turn_age","prompt_bytes","model_rounds","reply_class","heard_shape","cogent_sync"],"patches_verified":0,"patches_unverified":1,"scheduled_receipts":0}}
```

All counts must be measured by the authorized reporter, not guessed by the
parent. Zero means a measured zero, not missing data. If a required count is
unavailable, do not submit a report. The six optional metric categories above
are explicitly unavailable when not measured; no raw text or logs are accepted.
Reports are at most 4096 bytes, turns u32 and other counts u16; unknown fields,
unknown/duplicate unavailable categories and negative/overflow counts fail
closed. `number` is an increasing u64 request high-water mark per configured
face, persisted across restart (no request-counter resets). The parent assigns
a separate durable monotonically increasing `seq`, never caller-supplied.

The parent sends `cogent_opt.audit_summary` with the report plus bound `owner`
and `seq`. It waits for the real send outcome before replying `cogent.answer`
with `{"number":1,"audit_summary":{"seq":1,"status":"sent"}}`, or `failed`
for rejected/failed delivery, or `unknown` for an unrecognized outcome. `sent`
means routing accepted, **not** that metrics were independently verified or
that the child processed the report. One send may be pending at a time; another
request receives `busy` without consuming its request number. Replays at/below
the face's high-water mark and malformed/unauthorized controls are ignored.
There is no automatic retry. A lost/unsettled outcome stays pending rather than
risk a duplicate send. Corrupt saved state fails closed, never resets sequences.

## Readback and local proof

Read the child's existing `/data/state.json` through its authorized manage/read
surface: `state.native.summary_cursor` and `state.recent_journal` contain the
accepted `audit_summary`. The same scrubbed `GrowthEntry` goes through
`journal::record` into runtime logs. Confirm readback separately even after a
`sent` response. Counts do not mutate observations, patch state or scheduling.

Synthetic-only tests:

- `cargo test --locked --manifest-path surfaces/browser-runtime/guests/Cargo.toml --features cogent`
- `scripts/ci/cargo-test --locked -p coglet-kinds --test audit_parent_runtime`
- `cargo test --locked -p coglet-cogent-opt`

The native runtime test builds both genuine guests, routes emitted actions with
host-derived sender identity, reopens committed files and replays WALs. Guest
fixtures also cover rejected send settlement and closed bounds. These are local
proofs, not evidence of live execution or deployment.
