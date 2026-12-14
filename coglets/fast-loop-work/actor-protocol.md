# Private asynchronous Body Actor protocol

This is an opt-in application protocol, not a change to the frozen ABI. Hosts
supply authenticated Brain delivery, current body grants, atomic state/effects,
and physical cancellation/drain. Payloads and manifests are not grants.

## Receipt-driven guest

Install one `/code/body-actor.json` per Body Actor, using `body-worker-manifest.json`
with that instance's identity. Do not also install body-worker, many-bodies,
Face ask or Slow mission configs. Configuration is `actor::Config`:
`{coglet, body_id, fast, slow, programs: {name: [JSON command, ...]}}`.
Principals are full `coglet:`/`surface:` identities. Each of up to 32 programs has
1–1024 commands. State/config are bounded to 512 KiB. No LLM import is invoked.

Fast or Slow sends `actor.assign_program` or `actor.replace_program` with
`{body_id, generation, program, params}`. Generation is a positive, monotonically
increasing per-body integer, including across reopen; duplicates never replay.
The program must be installed. The guest emits `body.work` containing
`{body_id, generation, step, command, params}`; the adapter validates the command
and returns `body.receipt` containing `{body_id, generation, action, status}`.
`action` is the exact emitted action ID. Completed receipts advance one step;
repeated, foreign or stale receipts do not. A terminal receipt means the
operation has physically ended, not merely been accepted.

`actor.interrupt`, `actor.stop` and `actor.steer` carry
`{body_id, generation, params?}`. Steer changes params for the next operation.
Interrupt/stop drops queued continuation. Replace retains only the newest
assignment. Controls are processed before receipts in the same wake, so even a
completion ordered ahead of an interrupt cannot dispatch another old step.
`body.cancel` contains `{body_id, generation, action}`. Only a `drained` receipt
bound to its exact cancel action releases the body for a queued replacement.
Late work completions cannot masquerade as drain. No cancel escalation is sent.

Every five completed steps emits `actor.progress` with
`{body_id, generation, steps}` (at most 204 per finite guest program).
`actor.escalate` adds `reason`, emitted exactly once for completion or terminal
`surprise`, `refused`, `needs_help`. Progress is a non-LLM telemetry stream;
only escalation is routed to Brain reconciliation. The existing Slow mission
reducer ignores actor.progress: hosts must not translate it into planning wakes.

`many::Config` dispatchers forward authenticated Fast/Slow actor controls only
for installed body bindings, with Fast as action issuer. Host delivery routes
body_id to its separate installed Actor runtime. There is no global active
program: one body's pending operation cannot block another instance or Brain.
Existing parcel scheduling and its reservation/drain contract are unchanged.

## Executable built-ins and Factory scripts

Import `ActorRunner` from `sdk/factory-runtime/actor.mjs` (package subpath
`@coglet/factory-runtime/actor`). This composes the existing disposable-worker
`runSkill` executor; it does not synthesize scripts or call a provider.

    const runner = new ActorRunner({
      bodyId, programs: {walk: installedScript}, primitives, state,
      act: async (op, args, {signal, body_id, generation}) => adapter.act(op, args, {signal}),
      onProgress: milestone => telemetry(milestone),
      onEscalate: terminal => brainInbox(terminal),
      progressEvery: 5, timeoutMs: 30000, maxActs: 10000,
    });
    const {generation, done} = runner.assignProgram({program: 'walk', params: {steps: 20}});
    // Brain stays available; do not await done in its command-dispatch loop.

Program is an installed registry name or a Factory script artifact
`{code, target?, digest?}` accepted by runSkill. Product-specific programs and
physical adapters remain in the product repo. `params` and artifacts are copied
at admission. Script code is `async function run(ctx, params)`; it advances with
`await ctx.act(...)`, observation snapshots and `ctx.sleep(...)`. There is no
planner between receipts. `llm.*` and `factory.request` are refused even if
advertised by the host. Existing runSkill action, rate, CPU, memory and lifetime
bounds still apply. Genuine adapter refusals (`ok:false` or `surprise`) and
`needs_help` stop the script and escalate. Returning `{needs_help:true}` is also
an explicit escalation.

`assignProgram` / `replaceProgram` returns synchronously
`{body_id, generation, done: Promise<terminal>}`. `done` resolves (never rejects)
with `status: completed | cancelled | surprise | needs_help`, steps and optional
result. `interrupt()`/`stop()` abort synchronously and return the body drain
promise. The replacement starts only after the old worker terminates AND all
adapter futures settle. An adapter MUST honor AbortSignal and settle only after
physical drain; a stuck adapter deliberately blocks that body's replacement.
It never blocks other runner instances or authorizes overlapping physical work.

`steer(params)` makes latest params available as `ctx.state().actor_steer` at the
next receipt/observation snapshot; it does not mutate the original params object.
`handle({kind, body_id, ...payload})` maps the private actor command names to
these methods and rejects mismatched bodies. The caller authenticates Brain and
current assignment before calling; this local API is not an authority boundary.
Callbacks cannot break execution if they throw; progress is capped at 100
milestones per assignment. Callbacks must remain nonblocking telemetry sinks.
Cancellation is not escalation. Each body needs its own runner and physical
adapter binding; do not instantiate two runners over one body.

## Verification

Run `cargo test --locked --manifest-path coglets/fast-loop-work/Cargo.toml` and
`npm test --prefix sdk/factory-runtime`. `tests/actor.rs` and
`sdk/factory-runtime/test/actor.test.mjs` cover twenty zero-LLM steps, same-tick
preemption, exact cancel drain, stale receipts and independent bodies. These
are executable protocol/adapter tests, not a claim of live product deployment.
