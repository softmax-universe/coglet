# Editable Minecraft strategy skills

A zero-dependency Node >=22 skill pack for a Cogent's AIDE 2 daemon policy. The
scripts compose CraftMax body operations; they do not embed a Minecraft client,
Mineflayer, an LLM, privileged world access, or a new transport. All files,
including MIT provenance, are isolated in this directory.

## Offline verification

From the repository root, with no install or network:

```sh
node --test skills/minecraft/tests/*.test.mjs
```

The deterministic simulator exercises the production runner, schema snapshots,
and the actual executable policy through a spawned, test-only `aide` substitute.
It verifies completion for all twenty skills, failure recovery, partial chest
transfers, capability removal, checkpoint-before-dispatch, and no replay after
lost receipts or daemon restarts. This is not a live Paper/client, geometry,
protection-rail or connector qualification.

## AIDE integration contract (read before enabling)

There is deliberately **no hardcoded live connector mapping**. The pinned
`aide-harness` speaks `aide.2`; its CLI names match
`^[a-z][a-z0-9_]{0,63}$`, so `mc.state` and `mc.goto` are CraftMax semantic names,
not usable AIDE CLI names. CraftMax's legacy `surface.act` shim is not a current
AIDE app registration. This pack does not assume the pending connector PR has
landed. The example config contains placeholders, not discovered capabilities.

1. Run `aide registry --app APP_ID` in the target Cogent workspace.
2. Copy [config.example.json](config.example.json) into the policy data directory
   and replace every placeholder from that registration. Choose one explicit app,
   helper body (`h_...`) and authorized owner (`p_...`, not a display name).
3. The connected app must advertise the following **explicit adapter seam**:
   - State sensor: `subscribe.reports: "state"`, and `pull` accepting `{body}`.
     Its value is the exact CraftMax `mc.state` params object:
     `{seq,at,body,data:{pos,hp,inventory,owner,near,scan,entities,task,...}}`.
   - Optional query sensor: `pull` accepting
     `{body,deadline_s,args:{what}}`, returning an ordinary CraftMax terminal
     `mc.query` receipt. The runner asks `inventory`, `nearest_blocks`, `entities`.
     If absent, omit `query`: state already supplies these observations.
   - Each mapped actuator: arguments `{body,deadline_s,args}` exactly as in the
     corresponding CraftMax schema; result `{status,code,note,evidence}` exactly
     as in the result and operation schemas. An acceptance/job-ID response alone
     is not a terminal receipt. A connector that exposes query as an actuator
     instead of a pull sensor requires an explicit adapter change, not a guessed
     call. This seam is tested offline, not claimed to exist in deployed CraftMax.
4. Map only advertised operations. The runner re-reads the connected registration
   immediately before every act, validates both the pinned CraftMax arguments
   and registered arguments, and refuses missing, ambiguous, disconnected or
   unchecked capabilities. The small validator supports the schema keywords used
   by the snapshots; unsupported keywords, external references and recursive
   schemas fail closed. Inline supported registered schemas rather than weakening
   validation. Registration is an availability gate; the body still owns claims,
   reach, inventory, owner/away-work permissions and all protection rails.

Frozen translation verbs are `goto`, `follow`, `dig`, `place`, `collect`,
`blueprint`, `fill_area`, `clear_area`, `take`, `store`, `pickup`, `stop`. The
optional survival seam below adds nine explicitly mapped verbs. No synthetic
`logs`, `build_sites`, `reclaim`, `escape_liquid`, `dig_down`, raw movement input or
hidden exploration call is sent. Unsupported options are refused, not dropped.
Namespaced resources and hashed player IDs are preserved, never repaired.

## Factory gaps and live wakeup (CG-2)

`runPolicy` classifies owner requests against the connected registration each tick.
Existing matches use the normal runner; a strategy gap calls the injected
`provider`/`simulator` through `synthesizeSkill`, publishes only after verification,
and immediately runs the hot-loaded definition. Supply `synthesizedDir` to isolate
libraries (otherwise the CG-1 default is used). The standalone CLI has no embedded
LLM credentials/provider: without a host-injected provider, a strategy gap files a
`synthesis_failed` ticket rather than inventing a result. Negative, control,
alternative and malformed known-skill commands are rejected before generation.

`config.factory.sink` selects `{type:"file",path:"..."}` (the default is
`<data>/factory-tickets.jsonl`), `{type:"webhook",url:"...",headers:{...}}`, or
`{type:"github",repo:"owner/repo",tokenEnv:"GITHUB_TOKEN"}`. Only the GitHub
transport reads the named environment variable; never store its value in config.
A webhook receives the structured ticket and `Idempotency-Key`, and returns
`{id,url?}` or `{url}`. GitHub returns its issue number/URL. Network transports
are opt-in host-side Factory adapters, not generated-skill capabilities; the AIDE
world boundary still uses only `aide`.

Pending tickets and immutable request IDs persist under the policy data directory.
Repeated asks deduplicate by missing ops (sorted) or normalized semantic request,
not command ID. A lost sink reply retains `submitting` and fails closed: reconcile
the remote ticket and pending record before retrying. Do not delete that record
or steal a stale `.lock` while another process could own delivery. Interrupted
request `preparing` records likewise require reconciliation before reusing the ID.
Resolution is local pending-state resolution, not automatic closure of a remote
GitHub issue. Chat delivery is at-least-once across a crash between sending and
checkpointing, and never resubmits the ticket. Use one policy owner/data directory
for a body; persistent deduplication is scoped to that directory.

Required invariant: wakeups must use explicit, unambiguous, connected capability
mappings and never grant a new act or replay the original task. Suggested
mechanism: `config.factory.capabilityMappings`, for example
`{"mc.trade":"connector_trade"}`, watches future body operations not yet in the
runner's operation set. Normal known operations come from `config.operations`;
`mc.survival` watches the configured optional survival sensor. Each loop polls
registration via `capabilities.mjs`; after all missing ops appear, the ticket is
resolved and AIDE `chat` identifies it and invites a new request. Definitions with
a temporarily absent capability stay loaded but cannot execute; they do not block
unrelated requests or wakeups.

Offline tests cover all three policy paths, restart dedupe, capability refresh in
a running loop, sink payloads, unknown delivery, owner/control fences, structured
stop semantics, and supersession. They are not live webhook/GitHub/Paper proof.

## Run as a daemon policy

The entrypoint is executable and uses only the installed `aide` command. Let the
harness own AIDE credentials and connections; this policy does not read tokens or
open sockets. Register the executable with the harness's `daemon` trigger using
the deployment's normal `policy_run` interface. Its command is:

```sh
/path/to/skills/minecraft/policy.mjs \
  --config /workspace/data/coworld/minecraft-config.json \
  --task /workspace/data/coworld/minecraft-command.json \
  --data /workspace/data/coworld/minecraft-state
```

Use `--once` for one task followed by exit. Paths must refer to the Cogent's
workspace/data directory; the code directory stays read-only while running.

A policy cannot read the user's chat (AIDE's `aide chat` is output-only). The
Cogent reads the conversation and writes a trusted command file atomically, or
calls `skillRequest` itself. For example, a command file contains:

```json
{"id":"wood-001","text":"gather wood 4","requester":"p_REPLACE"}
```

`requester` must be the actual requester supplied by the Cogent, never a name
claimed inside chat text. Phrase dispatch requires an exact owner match. Direct
skill commands are trusted Cogent instructions, for example:

```json
{"id":"shelter-001","skill":"build-shelter","params":{"x":4,"y":64,"z":4}}
```

The daemon subscribes continuously and drains state lines independently of slow
acts, retaining at most one latest reading. Every skill tick uses a fresh state
pull and optional queries, so buffered pre-act observations, gaps and subscription
sequence resets are never mistaken for post-act evidence. A subscription error
stops the policy; it never tight-reconnects. The loop is sequential: one act at a
time. State/query time is not Minecraft daylight; `obs.time` is `null` unless an
explicit survival sensor reports `daylight`.
Yaw, food and collision flags are not fabricated. A conservative hostile-species
allowlist is used (never players, pets, passive or neutral creatures). `obs.items` sums
occupied stacks; blocks retain absolute positions plus derived relative offsets.
Task parameters are policy-owned, separate from the body's running action ID.

New command IDs supersede a running task only **between** terminal acts; an act
can take up to 60 seconds (CLI bound 75 seconds). To stop following, submit a new
ID with `{"skill":"follow-friend","params":{"stop":true}}`. Superseding a skill
is not itself a world stop; the explicit stop operation must be advertised and
succeed. Status and failures are written with `aide chat`, not per block.

## Skills and deterministic phrase grammar

Each plain ESM `.js` exports `policy(obs,mem)`. Read/edit these workspace files,
compose the shared helpers, run tests, and restart the daemon to load edits. No
generated concatenation or per-block model call is needed. `skill-recall.js`
builds an index from the actual `// phrases:` headers. It accepts only complete,
unambiguous owner commands, optional leading `please`, and supported argument
tails. Questions, quotes, negation, compound commands and unconsumed words do not
act; return `null` to the Cogent for judgement.

- `gather-wood`: `gather wood 4` gains four logs; `gather wood total 12` targets a
  held total. Uses exact observed vanilla log/stem resource IDs, one bounded
  relocation on known navigation/claim failure, and fails on no inventory gain.
- `go-to`: `go to -12,64,8`, `go to p_PLAYER_ID`, `come here`. Integer coordinates
  only; direct parameters support x/z with current y, r=1..8 and timeout=1..60.
  `gentle:true` is refused because CraftMax has no such navigation argument.
- `follow-friend`: `follow me for 90 seconds` splits into <=60-second acts;
  `follow me` continues until superseded/stopped or the configured tick budget.
  A stop task waits for its own confirmed `mc.stop` receipt before completion.
- `unstick`: `get unstuck`, `i am stuck`, `unstick`. At most three deterministic
  cardinal navigation legs; retries known path failures, not raw player inputs
  or an invented yaw. Confirms movement or an arrival receipt.
- `build-shelter`: `build a hut at 4 64 4`, or an unparameterized shelter phrase.
  Default is a 4x4x4 shell (56 blocks); automatic sites require every envelope
  cell to be explicitly observed empty. Otherwise supply an explicit site; the
  body remains authoritative on placement. Direct params allow `blueprint`
  floor/wall/pillar, integer `size`, `block` and complete x/y/z. The envelope must
  fit 96 cells. It gathers missing material but does not craft; a skipped/partial
  blueprint is not reported done. Lighting is explicitly unsupported.
- `scout-stash`: `stash items minecraft:oak_log 4 at 2 64 0` or
  `get it from the chest minecraft:oak_log 4`. Direct params are `mode` stash/fetch,
  `item`, positive `count`, optional `chest:{x,y,z}`. Without coordinates it uses
  the nearest observed chest/barrel/shulker box. Stash defaults to all held copies;
  fetch defaults to one. Partial confirmed counts are accumulated. Missing
  storage fails visibly, with no invented chest crafting or implicit theft bypass.
- `haul`: `haul items minecraft:oak_log 70 from 2 64 0 to 10 64 0`. Direct params
  `source`, `destination`, `item`, `count` compose goto/take/goto/store in <=64-item
  trips. Only actual moved counts count toward delivery; failures report delivered
  and in-transit progress. Transfers are never blindly retried after failure.

## Wave 2: optional survival profile

All thirteen additional files are editable `(obs, mem) => output` ESM strategies.
The full library contains twenty skills (the seven Wave 1 entries include `haul`).
`skillAvailability` explains missing operations and `availableSkills` filters the
library using the connected registration plus explicit config mappings.
`skillRequest(text, {requester, owner, registry, config})` hides unsupported matches.
Without registry/config it is a syntax-only parser, not authorization. The daemon
always supplies current registration; direct runner tasks also preflight Wave 2
requirements. `kind: "player"` is not a permission bypass. A survival-capable
helper can unlock the same library without claiming player kind.

The nine optional methods are **not present in the pinned CraftMax schemas**.
Per the operator-authorized offline scope, `survival-contract.mjs` defines a local,
simulated adapter seam, not an upstream protocol extension or proof of a deployed
connector. A future real bridge must explicitly implement this seam or update the
adapter and tests together. The unchanged `contracts/craftmax` directory remains
the frozen Wave 1 input. Do not enable these mappings against a merely similarly
named actuator: its arguments AND terminal result semantics must match.

Each optional payload is `{body, deadline_s, args}` (1..60 seconds). All resources
are namespaced, all coordinates integers. Exact `args`:

| Method | Args | Meaning owned by the body |
| --- | --- | --- |
| `mc.craft` | `item, count` | Produce up to count output items using normal recipes and an accessible/carried workbench; never conjure ingredients. |
| `mc.smelt` | `item, count` | Process up to count input items using normal furnace/fuel access. |
| `mc.torch` | `x, y, z` | Light the indicated reachable trail location from carried torches. |
| `mc.harvest` | `crop, count` | Gather up to count perceivable ripe crop items with normal access/replant rails. |
| `mc.till_sow` | `x, y, z, seed` | Plant one carried seed on the indicated soil. |
| `mc.explore` | `goal, distance, y?` | Bounded search or safe body-owned descent/ascent; goal is search/descend/surface, distance 1..32. Descent must stop at liquid, unsafe drops or protected terrain. |
| `mc.attack` | `mob` | Attack perceivable hostile species only; never choose a player, pet, passive or neutral creature. |
| `mc.eat` | `item` | Consume one carried food item. |
| `mc.sleep` | `x, y, z` | Sleep in the indicated accessible bed. |

Optional receipts are `{status, code, note, evidence}`. Status is
done/failed/rejected/timed_out; done code is the verb (`craft`, `sleep`, etc.).
Evidence has only `item`, `count`, `pos`, `mob` as applicable: craft/smelt/harvest
require the recipe/crop-matching output item and 1..requested count; eat requires matching item/count=1;
till_sow requires matching seed/count=1/position; sleep/torch require matching
position; explore requires terminal position; attack requires matching species.
Rejected item-moving evidence is refused. Contradictory or missing terminal
evidence holds durable unknown custody rather than retrying. Fresh inventory,
not claimed output count, determines mining/crafting progress.

Optionally map `config.survival` to a registered pull sensor accepting `{body}`.
It returns `{body, food?, daylight?, light?, sky?}` with food 0..20 and light/sky
0..15. It is pulled fresh alongside frozen `mc.state`; missing fields remain
unknown. Eating fails explicitly without food observation. This separate sensor
does not change the frozen state envelope or infer hunger from helper/player kind.

Wave 2 behavior and bounds:

- `craft-tools`: tier wooden/stone/iron/diamond, kinds pickaxe/axe/sword/shovel/hoe;
  inventory-driven plank/stick/workbench prerequisites and visible resource collection.
- `mine-stone`: count gains (default 8) or explicit held total, max 256; make a
  wooden pickaxe when needed, two bounded relocations, visible stone only.
- `mine-iron`: count gains (default 3) or total, max 32; stone pickaxe first,
  optional smelt=true, exposed ore or at most four body-owned search/descent legs.
- `mine-down-safely`: `dig down to 12`, or params.y; no unsafe goto-through-rock
  substitute, and stops on observed liquid, close hostiles, low HP or no progress.
- `tech-tree`: `make a wooden/stone/iron pickaxe`, or params.goal including
  diamond/diamond_pickaxe; resumes at the first inventory-unmet stage. At most
  six ore-search legs; depleted fuel or ingredients fail visibly.
- `delve`: diamond (default) or diamond_pickaxe, count 1..8; compose tech tree,
  keep at most 24 lit return waypoints, retreat to entry on danger/supply exhaustion.
  Supply a usable food/torch kit first. Armor equip and autonomous resupply are not
  invented: no armor actuator exists in the authorized nine-operation profile.
- `prepare-for-night`: eat when hunger is observed, navigate to a seen bed and
  consume its sleep receipt; without a bed use Wave 1 shelter (optional x/y/z).
  No automatic sunrise dismantling without placement ownership evidence.
- `eat-when-hungry`: below 15 by default (params.below 1..20); consume one carried
  supported food. No food or unknown hunger produces an actionable failure.
- `get-food`: harvest (default), cook or sow; count 1..64, namespaced crop/seed.
  Supported harvests are wheat/carrot/potato/beetroot; cooking accepts raw iron
  only in the mining chain, and beef/porkchop/chicken/mutton/rabbit/cod/salmon/potato
  in the food chain. Recipe outputs are explicit, not arbitrary item claims.
  Sow only into explicitly observed clear soil and count confirmed plantings.
  Hunting, breeding and fishing are not emulated through hostile-only attack.
- `fight-hostile`: nearest allowlisted hostile, optional namespaced target,
  stops on low HP; bounded no-progress detection rather than infinite attacks.
- `flee-and-return`: at most six integer navigation legs away from perceived
  threats, then return to the start only when no currently perceived threat is
  close to it. No raw sprint/yaw/jump controls are synthesized.
- `guard-friend`: continuous hostile-only attack/follow, player/r parameters;
  stop=true completes only after its own confirmed stop receipt.
- `seal_lava`: lava (or water), radius 1..8, carried block. Under frozen
  `mc.place` this **caps observed air cells above liquid**, not source replacement
  or a guarantee that unseen flows are stopped. Refuses unknown/occupied caps,
  close footing, incomplete observations and missing blocks. No liquid-replacing
  actuator is invented; the narrower completion meaning is intentional and visible.

Every strategy consumes pending terminal receipts before judging completion.
Known failures stop the task; deliberate retries use new task IDs. Inventory-
judged stages resume from actual holdings, not from an assumed previous success.

## Durable custody and recovery

The data directory is private (0700); checkpoint files are 0600. An exclusive
`policy.lock` prevents two daemons from driving the same directory. Use exactly
one policy owner per body, including across data directories; this pack cannot
arbitrate independent Cogents. Checkpoints are atomic, fsynced replacements:

- `current.json` points to the current task ID.
- `tasks/ID.json` retains the immutable task, memory, last terminal receipt, and status.
  Checkpoints are bound to the configured app, helper body, owner and mappings;
  changing that identity refuses resume. Use separate data directories per world.
  Completed/failed/superseded IDs do not run again. Always use a fresh ID for a
  deliberate retry. Do not delete these records and then reuse their IDs.
- Before an act, `tasks/ID.json` records `in_flight` and its exact intent. Transport
  timeout/closed errors, malformed receipts or interruption become
  `outcome_unknown`; on restart, persisted `in_flight` is treated the same way.
  Even a new task is blocked until reconciliation. An AIDE exit code 0 is not
  enough to claim Minecraft success.

After a crash, first ensure the old daemon **and its aide children** are no
longer running before removing its stale lock. For an unknown outcome, inspect
the checkpoint, pull fresh body state (and inventory/container observations as
needed), and decide what actually happened. Do not mark it done just because a
process exited. Preserve the original evidence; after reconciliation, archive the
unknown task record, replace the command file with a new unique task ID, and
remove `current.json` to release the global hold before restarting. Never blindly resubmit an uncertain transfer or
build. This manual reconciliation is intentional because the frozen CLI seam has
no durable action-ID lookup or idempotency key.

Checkpoints are bounded per task, not automatically garbage-collected: the
Cogent/deployment owner owns retention of retired IDs and world/player-specific
memory. No secrets, raw chat history, or append-only telemetry are recorded.

## Provenance

See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for the pinned coworld source,
Mindcraft and Voyager MIT attribution, adaptations, and exact AIDE/CraftMax
reference revisions. Contract snapshots are read-only qualification inputs, not a
new CraftMax protocol fork. Production connector/native-body verification remains
separate from this offline skill-pack qualification.

## CG-1: verified skill synthesis and live reload

`classifyRequest({request, recallResult, advertisedOps, skills})` is pure. It
returns `matched`, `missing_skill`, or `missing_capability` with exact missing
`mc.*` names and the CraftMax target repository. Recall accepts its existing
`{skill,params}` shape; `coversIntent:false` marks a rough hit. Explicit op names
and conservative intent hints override a rough match. Unknown prose is a skill
gap, not evidence for an invented body capability. A trusted intent resolver may
also pass `{text,requiredOps}` as the request. Classification never grants acts.

`synthesizeSkill({request, advertisedOps, provider, simulator, synthesizedDir})`
is an explicit host API, not a background LLM loop. `createLLMProvider({generate})`
connects the host's real authenticated model client (string or `{source}` reply);
`fixtureProvider([source1, source2])` is deterministic and network-free. The hook
receives messages and an AbortSignal. Attempts are limited to 1..2 and model calls
to 30 seconds each. Failure returns `{kind:'synthesis_failed',gap_kind,attempts,
failures}` for CG-2; this slice does not file tickets or automatically invoke
synthesis from player chat.

Generated ESM exports literal `id`, `description`, `requiredOps`, optional
`phrases`, and a synchronous `step(obs,mem)`. Default object and named exports
are supported. Without phrases the ID with hyphens replaced by spaces is used.
Generated skills are fixed-request strategies with no task parameters. Outputs
use the existing `{act:{kind,...},done,failed}` convention. See the exported
`generationContract` for the precise generator prompt.

The static checker parses with vendored Acorn 8.15.0 (MIT license in
`vendor/LICENSE`) and rejects imports (including relative imports), calls,
globals, eval/Function/process, network APIs, prototypes, loops, getters,
destructuring, spread and dynamic property keys. The supported subset is literal
objects/arrays, local variables, if/return, simple assignment, primitive
arithmetic/comparisons, logical/conditional expressions and property access.
Every returned act is a literal object with one declared, advertised kind.
Generated source is never imported or evaluated by Node: a closed AST interpreter
runs it with JSON-only inputs and no host functions. Source is capped at 32 KiB,
ASTs at 4,000 nodes, each tick at 10,000 instructions and intermediate JSON values
at 64 KiB. Sparse-array growth, cycles and nonfinite numbers are refused. Runtime
act schemas and advertised/declared ops are checked again before dispatch.

The default simulator uses the existing deterministic survival fixture and the
production `MinecraftRunner`, with a hard 1..200 tick bound. An optional trusted
`simulator()` factory returns fresh `{io,config,verify?}` fixtures per replay;
`verify({io,runner,result,ticks})` must return true when supplied, so a scenario
can enforce a world objective rather than trusting a candidate's `done` flag.
A boolean "passed" result cannot bypass the runner. Failed/unknown receipts,
crashes, invalid acts, objective failures and exhausted budgets cannot publish.
The default gate proves clean termination, not arbitrary natural-language intent
or live Paper correctness. Deployers should supply request-specific objectives.

Only passing sources are published as owner-private `<id>.mjs` files (default
`~/.local/share/coglet/skills/minecraft/`) using atomic create-only publication.
Existing IDs and builtin replacement are refused. `reloadSynthesizedSkills()`
accepts the same directory, ops, simulator and tick options; it reads bounded
regular files without following symlinks and always statically checks the
entire directory, then atomically swaps one immutable library snapshot. Replay
is opt-in: only an explicitly supplied `simulator` requalifies every file
against that world/objective. Synthesis qualifies its candidate before publication;
its reload does not replay unrelated skills against the newest request's goal
or a different default world. A bad
file preserves the old library. Removing a file removes it on the next reload.
Disk is host-owned; source is still treated as untrusted on every reload.

Existing imports of `skills`, `skill-recall.js`, and `commandTask` see the new
snapshot immediately in the same process. Reload is explicit (no filesystem
watcher); the synthesizer triggers it on success. Live registration filtering and
pre-dispatch schema/capability checks still apply. Running tasks pin their old
code across reload; synthesized checkpoint bindings include the source digest,
so a restart cannot resume a checkpoint under changed code. A separately started
process must explicitly reload its approved directory before dispatch. CG-2 owns
policy startup/trigger/ticket/capability-refresh orchestration.
