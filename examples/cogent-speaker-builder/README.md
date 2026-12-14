# Speaker / builder / narrator / policy wake plan

This reference composition separates user-facing speech, background work,
periodic narration and a bounded Wasm policy. It ports the topology idea from
[#331](../../docs/ideas/speaker-builder-policy-wakes-pattern.md), not code.

## Check offline

From the repository root, with Python 3.10+ and `jsonschema==4.23.0` installed:

```sh
python3 examples/cogent-speaker-builder/check.py
```

The seven named unittest checks validate every embedded guest manifest against
[the frozen manifest schema](../../spec/manifest.schema.json), resolving all
references from checked-in schemas only. No network, compiler, Wasm engine,
model, browser or wall clock is used. The docs CI job runs this same command.
The frozen synthetic input recording and literal expected output live in
`TRACE` and `EXPECTED` in [check.py](check.py), keeping the fixture beside the
checker without a separate generated artifact. Replay must exactly match all
seven wakes twice, including after JSON object-key reordering. Negative checks
cover grants, guest paths, duplicate identities/wakes, schema violations,
unknown targets, source pins, reserved events, ordering and clock boundaries.

## Composition format and existing guests

[manifest.json](manifest.json) is an example-only composition wrapper, not an
installable runtime manifest. Its `coglets.<role>.manifest` objects are the
schema-valid ABI 1.0 manifests. Do not pass the wrapper to `cogletd`. The frozen
schema intentionally has no `wakes`, role or multi-coglet fields; no schema or
runtime change is introduced here.

| Role | Existing guest | Meaning in this example |
| --- | --- | --- |
| speaker | [speech-echo](../../coglets/speech-echo/src/lib.rs) | Sole speech writer; echoes `speech.end` text via `speech.speak_chunk`. No conversational model is claimed. |
| builder | [fast-loop-work](../../coglets/fast-loop-work/README.md) | Existing asynchronous `intent.assign` consumer; needs its documented WorkRouter provisioning before actual execution. Not a new coding agent. |
| narrator | [counter](../../coglets/counter/src/lib.rs) | Identity-independent guest counts hourly inputs in `/data/count` and logs them; a diary stand-in, not prose generation. |
| policy | [fast-loop](../../coglets/fast-loop/README.md) | Existing Wasm policy, driven by `counter.state`; policy installation and native grants remain required before action emission. |

Speaker's identity matches its guest constant. Builder and policy retain their
checked-in manifests exactly. Narrator retains counter's manifest except for a
unique instance identity, avoiding builder's `b…b` identity. Each instance needs
its own filesystem, journal and runtime handle; no role waits on another role's
completion. The recording puts speech at an hourly tick while builder work is
outstanding, demonstrating independent wake selection, not measured latency or
concurrent Wasm execution.

## Declarative wakes

Each declaration binds a target role, exact event kind and adapter source pin.
Event wakes match both source and kind. The `e…e` and `f…f` surface identities
are fixture pins, not authenticated credentials. `grants` lists the exact union
of subscriptions and required operations for each guest. These declarations
are provisioning requirements, never authority: a real host must authenticate
sources and independently enforce current operation grants/resource leases.

The narrator's `cron: "0 * * * *"` is the only supported cron expression in this
finite example. It plans an ordinary `test.echo` adapter input at each UTC hour
boundary. It does not mint `runtime.*` events, use a new timer ABI or imply
that the router understands cron text. A production adapter could translate a
schedule into admitted ordinary events; this example only replays the plan.

Time is integer logical microseconds relative to a UTC hour boundary, with
window `(start, end]`: resuming exactly at an hour does not redeliver that tick.
Ties use declaration order, then recording order. Input events must already be
nondecreasing; replay never silently sorts a malformed recording. Each matching
record is delivered once per declaration, including distinct same-time events.
Cron and event wakes remain separate. The two-hour fixture includes both
boundaries, unmatched speech partials and a correctly named event from the wrong
source. Windows are bounded to 24 hours and recordings to 1,024 events.

## Proof boundary

This is a schema and deterministic wake-plan replay example, not a live router
integration, an ABI trace replay, a browser/editor smoke test, a guest build or
a deployed multi-agent system. It does not execute guests or simulate their
actions/completions. Use the guests' linked tests and documented publication,
provisioning and runtime paths for those claims. Runtime, capability/security
contracts, scheduling and provider behavior are unchanged.
