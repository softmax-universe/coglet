# Face work authorization: unavailable until a consumer is installed

## Current S1 disposition

The historical investigation below identified an unsafe speculative path. S1 now
removes it: valid `do`, `ask` and `remember` calls return a single terminal
`unavailable` error using the existing speech result contract. Invalid arguments
return `invalid_argument`. Face emits no `intent.request`, subscribes to no
`intent.report`, and cannot turn unverified reports into provider results.
Legacy pending mappings are discarded without claiming external cancellation.

ADR-0051 PR #292 was independently approved at `c950dec1`; approval is not an
installed binding or consumer. Real work remains deferred behind that contract,
its catalog, durable admission/provenance, and a registered authorized consumer.
No instant `started` function result or later injected system message is used.

Verification for this disposition: `cargo test --locked --manifest-path
coglets/face/Cargo.toml` passed 16 controller and 8 tool tests. This is guest
qualification, not installed consumer, native provider, or acoustic proof.

## Historical investigation (before fail-closed correction)

Investigation: 2026-12-01, S1 `1402f9e5`, main `3f2203e8` (including PR #286's
companion catalogs). This is an implementation inventory, not a new protocol.

**ADR-only prerequisite:** [ADR-0051, PR #292](https://github.com/softmax-universe/coglet/pull/292)
(head `905e8490`). No application-protocol implementation was added because the
required binding does not exist. Token minting (PR #290 / ADR-0050) and native
capture qualification are independent blockers.

## Exact missing chain

`provider function -> speech.work_intent -> Face intent.request` exists on S1.
The following chain does **not** exist in the installed app:

`bound/granted intent.request -> authorized work-router adapter -> real installed
app-work consumer -> retained authenticated intent.report -> Face terminal result`.

Evidence and affected ownership:

| Location | Finding |
| --- | --- |
| `spec/capabilities/bindings.md` and catalogs on S1/main | No `intent.request` / `intent.report` binding. Unknown operations fail closed. |
| `coglets/face/src/tools.rs` | Emits `{kind,call,text,app?}`; design UserIntent instead uses `{to,intent,text,context?}`. Neither is a release-pinned application contract. |
| `coglets/face/src/lib.rs` | Accepts report source shaped as `hub:<hex>` and resolves by call; lacks retained exact executor/report-authority binding. Must change with the reviewed contract, not bypass admission. |
| `coglets/face/manifest.json`, `tools/install_speech_echo.py` | Do not require/grant `intent.request`; adding it alone cannot install a binding or consumer. |
| `Surface/Sources/SoftmaxAppSurface/AppSurfaceProvisioning.swift` | Selects existing speech/app operations; excludes `intent.report` as non-adapter observation. No intent catalog is installed. |
| `Runtime/Sources/SoftmaxRuntime/RuntimeHost.swift` | Pumps embedded surface/SDK and app backend; no authorized app-work dispatcher/report-return implementation. |
| `spec/hub-protocol.md`, Event and action relay / Inbox | `hub.events` carries admitted events, not arbitrary device-originated actions. `hub.inbox` is router-to-device with explicit actor/ticket authority, not a native work-submission shortcut. |
| `docs/adr/0048-scoped-memory-query-boundary.md` | Initial `memory.write` is trusted-local administrator only; provider `remember` cannot borrow that identity or private-provider disclosure authority. |

ADR-0049 proposes native companion adapters, not an installed reasoning/app-work
consumer. A parsed provider request, connected hub, pinned browser/MCP catalog,
or staged speech call is not evidence of background work execution.

## Proposed bounded implementation after architecture review

PR #292 proposes an optional pinned `intent` adapter catalog using ordinary
existing action/event transport. A registered real consumer must independently
hold its existing grants; the adapter is admission/provenance plumbing, not a
native agent or direct actuator. Initial local-only `do` can target a genuinely
installed authorized app service. `ask` requires a real authorized reasoning
service. `remember` remains unavailable until an actor-authorized memory contract
exists. Unsupported paths terminate honestly; no echo or model-predicted success.

The ADR separates durable admission (`working`) from terminal evidence. For the
existing speech-work contract, an immediate granted backchannel/cue can acknowledge
admitted work while the one provider function result remains pending. It must not
complete the function with `started` and then send a second result. A provider that
cannot continue while a function is pending requires a separate reviewed durable
job/completion contract; the current bridge does not prove that capability.

Required implementation tests are named in PR #292: closed-schema conformance,
missing authority/consumer refusal, durable admission, exact executor provenance,
working-versus-terminal transitions, crash/unknown receipt reconciliation, bounded
no-report timeout, and installed guest-to-real-consumer-to-provider completion with
barge-in/revocation disclosure fences. They are **proposed gates, not tests run**.
No real do/ask/remember completion, native provider/acoustic proof, new grants or
spec changes are claimed by this investigation.
