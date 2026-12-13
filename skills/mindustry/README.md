# Mindustry skill pack v1

Editable deterministic `(obs, mem) => ({act, mem})` strategies, phrase recall and a
single-world/seat executor. Node.js 22 or newer; ESM; no npm dependencies. All
strategy code is local to this directory. The native game, authenticated transport,
visibility policy, grants, save/reset custody and command execution remain owned
by mindister/coworld, not this pack.

## Run and embed

```sh
node --test skills/mindustry/tests/*.test.mjs
python3 scripts/check_structure.py
python3 scripts/check-assets.py
```

```js
import {recall} from './skill-recall.mjs';
import {Runner} from './runner.mjs';
const hit = recall('mine copper to core', {});
const runner = new Runner(hit.skill, {
  planId: 'request-123', streamId: 'world-incarnation/seat', mem: hit.mem,
});
const output = runner.step(freshSnapshot, correlatedNativeFeedback);
// The owner dispatches output.commands.map(d => d.command) exactly once.
// Save the dispatch envelopes to correlate the ensuing native result rows.
// Invoke step with a subsequent fresh snapshot, preserving the same runner.
```

A runner is one finite plan, not an unattended campaign controller. Start another
runner for the next player order and carry its returned `mem` (including the
blueprint) into recall. The owner must use unique request IDs within each stream
and a new stream/runner after reset, load, fork, seat change or transport identity
loss. It must not reconstruct a runner and resend uncertain commands after a
process crash. Runner memory is not a durable execution journal.

### Observation inputs and AIDE 2 integration boundary

`observe` accepts either:

* A fresh full native Evaluation observation: `tick`, `team`, `controlled`,
  `inventory`, `buildings`, `units`, `plans`, plus the native `catalog` and optional
  initial `map` (`width`, `height`, `palette`, count/index `runs`). The catalog/map
  can be attached from their same-world initial observation by the owner.
* An owner-selected snapshot envelope `{summary, slice, catalog, context}`.
  `summary` is the mindister v0 WorldSummary; `slice` is its v0 WorldSlice with
  full fresh `buildings` and `plans` layers and optionally `units`/decoded `tiles`.
  Their `stateVersion`s must be identical. Regional snapshots must retain the same
  region/team for a runner; changing observation scope requires a new runner.

AIDE 2 consumers can use the second selected-snapshot form, without changing the
native schema. No separately specified AIDE 2 wire schema exists in either pinned
reference repository; this pack does not invent a second transport or claim to
parse arbitrary AIDE 2 messages. The owner supplies the documented projection,
not raw MDR1 deltas or a lite observation relabeled with a newer tick. `context`
is a local derived-data input, never an extension written into mindister's schema.

Native rows use the reference's 16-field building and four-field plan layouts.
Complete odd/even footprints, native catalog IDs (not legacy palette IDs), ore
patches, named core items, damaged structures, builder position, queue reservations
and enemy units are exposed to skills. Missing terrain is unplannable. Static
terrain walls are initial data, not proof that an obstacle is still present after
breakage: they stay blocked unless `context.clearedStaticTiles` attests clearance.

Optional selected `context` fields (absence is unknown, not zero):

| Field | Meaning |
| --- | --- |
| `powerBalance` | Producer measurement `{value, unit}`; no assumed unit/sign conversion. |
| `productionRates` | Named item to `{value, unit}`; the progression policy requires positive selected copper/lead income. |
| `waveCountdown` | Explicit nonnegative ticks remaining, not parsed from display-only `nextWave`. |
| `maxHealth` | Block name to native maximum health for damage detection. |
| `outputItems` | `"x,y"` producer anchor to confirmed output item; used for ammo/factory feeds. |
| `enemySpawns`, `flyingUnits` | Selected spawn coordinates and native flying unit names. |
| `jammedBelts` | Explicitly diagnosed friendly conveyor anchors safe to reset. |
| `recoverableRuins` | Neutral, breakable, unprotected ruin anchors explicitly approved for recovery. |
| `poweredTiles` | Confirmed powered construction anchors for native menders. |
| `fullUnitLayer` | `true` only if the regional envelope actually carries the entire fresh world unit layer; required to infer old-builder queue loss. |
| `floors` | Native floor metadata by name: `placeableOn`, `deep`, `solid`. Without it a conservative land-name policy excludes liquids/space. |
| `powerNodeRange` | Native small power-node link radius in tiles, default 6 for the pinned native content. |
| `clearedStaticTiles` | Same-world cleared initial obstacle coordinates as `"x,y"` strings. |

The reference v0 summaries do not natively supply power balance, machine-readable
wave countdown, max health or production rates. This pack never manufactures
those values. Unknown values remain `null` and gated strategies wait for evidence.
Core inventory is the supplied seat/core inventory, not an invented multi-core sum.

### Action and receipt contract

Skills emit arrays of local typed actions. The six mindister intent types lower
using explicit conventions: place has a native block name plus absolute rotation
0 east / 1 north / 2 west / 3 south; rotate is only a signed one-step `-1`/`1`, not
an absolute direction. `configure.config` is explicitly tagged `scalar`
(`type` 0–5 and integer `value`), `point` (`dx,dy`), `text`, `reset`, `points`
(flat relative integer pairs) or `bytes` (0–255). Arrays are at most 1024 cells.
Boolean scalars are canonical 0/1. `set_processor_code.code` is mlog, never JS,
bounded to 4096 UTF-16 code units AND 4096 UTF-8 bytes (conservatively stricter
than the native Java character check). Nothing evaluates that source locally.

`place`/`deconstruct` use `buildBlock`/`breakBlock`. `configure` lowers to the six
matching native configure commands, and processor code to `configureCode`.
`open_panel` fails with `UNSUPPORTED_OPEN_PANEL`, emits no command, and never
becomes `tap`. `mine` and `move` are native-only local actions (`intent: null`),
not additions to mindister's six-value intent enum. `move` carries `dx,dy`, not a
destination. Native command rows are arrays `[name, ...arguments]`.

Each dispatch carries `streamId`, `planId`, `intentId`, `index`, `attempt`,
`stateVersion`, the native `command`, and (for schema intent types) `intent`.
The owner must bind feedback to the exact stream/dispatch before calling `step`.
Feedback copies that identity and adds `status`, `reasonCode`, `nativeStatus` and
the observed result `stateVersion`. A host queue-return `1`/`0` is not feedback.
Native response arrays must be correlated by the owner against the exact batch;
the runner does not guess request identity from coordinates or array positions.

`accepted`/`ACCEPTED`/native `accepted` only marks admission. The index remains
in `remainingIndices`; an absent queue entry, partial construction or same-tick
building never makes it complete. A subsequent tick must show the intended
completed block/rotation, removed building, tagged configuration or mining target,
then the runner emits `succeeded`/`OK`. Directional move and compressed processor
code cannot be reconstructed reliably from these rows and require an explicit,
correlated later authoritative `succeeded`/`OK` receipt. Breaking a static obstacle
with no current building row likewise needs authoritative completion; initial
terrain cannot prove its removal. Such an owner receipt
is an integration obligation, not a native `accepted` relabeled as completion.

Only one logical action can be in flight. Later dependent actions wait, avoiding
unloader configuration before construction and rebuild before deconstruction.
Admitted construction emits per-tick auxiliary directional movement when native
`catalog.unitTypes[].buildRange` shows the builder is too far away. Those rows
have `index: -1`, `auxiliary: true` and distinct identities; their admission cannot
complete a construction. Unknown build range produces no guessed movement.
The owner still owns collision-safe movement for grounded units; the ordinary
native builder is a flyer. No real-time cadence or wall-clock throughput is claimed.

Recovery is deterministic:

* `queue-full`: exponential tick backoff, 6 through 240 ticks. Known 64-plan native
  capacity pauses admission. Native `buildBlock`/`breakBlock` can fold capacity
  into `invalid-place`/`invalid-break`; at a fully observed 64-plan queue these
  get backoff too, without changing their raw diagnostics.
* `invalid-place` otherwise: exclude that anchor and replan unadmitted remainder
  with a new intent epoch. It is not asserted to mean occupancy; native validation
  can also reject resources/capabilities. Previously completed effects stay in
  the world and the skill must account for them.
* `builder-dead`/`unit-dead`: pause, await a subsequent live replacement, re-anchor.
  Previously admitted construction is not blindly retried: only a fresh full
  unit layer proving loss of the old builder and its queue permits resubmission.
  Otherwise it remains tracked/uncertain until observation or owner reconciliation.
* `invalid-break`, `invalid-order` and other diagnostics: fail explicitly and
  preserve the native string. Missing receipts are uncertain, not retry authority.
* Pending native plans reserve full footprints; conflicting construction waits
  rather than silently overwriting a human/native queue.

`remainingIndices` and results identify the current planning epoch via intent IDs;
a replan replaces only the unadmitted plan (there is at most one submitted action).
An empty strategy output means no eligible work in this selected snapshot, not
proof of a functioning economy, victory, successful healing or on-time defense.

## Strategies and recall

The first `// phrases:` comment in each allowlisted skill is the editable trigger
index. Normalized whole-token phrase matching chooses longest match, then stable
skill-name tie order. User text is never a path/import or executable source.

* `bootstrap-extraction`: nearest copper, lead, coal patches; entire drill footprint
  reserved; refuses mixed-ore footprints instead of guessing native dominant-ore
  ties. Routes downstream-first, then builds the drill.
* `route-conveyor-belt`: bounded deterministic A*, Manhattan heuristic, terrain,
  building/queued footprints and self-loop avoidance. Straight perpendicular
  crossings become junctions; only source-belt splits become routers.
* `build-defense-perimeter`: observed approach or explicit cardinal order, wall
  first, spaced duo/scatter/salvo, outward facing, ammo/access lanes retained.
  Records an explicit wave deadline; does not promise impossible build times.
* `supply-turret-ammo`: confirmed copper/lead/graphite output to hungry native
  turrets; core supply requires an item-configured unloader, never passive core
  dumping. Explicit diagnosed jams get break/rebuild reset, not fake cargo deletion.
* `repair-damaged-base`: blueprint breached walls before drills/belts; approved
  neutral-ruin recovery. Damaged friendly structures use powered native menders,
  not destructive replacement falsely labeled healing.
* `advance-power-and-silicon`: selected stable copper/lead income and reserve gate;
  coal-fed combustion/graphite, coal+sand-fed silicon and bounded power-node links.

Strategies propose work; native resource, technology, territory, range, replacement
and configuration validation remains authoritative. This is not a paid research,
sector travel, campaign objective or native victory controller.

## Verification limits and provenance

The tests use explicitly synthetic, contract-shaped snapshots and a small fake
executor. They prove offline planning, action lowering and bookkeeping/recovery,
not native construction success, supply throughput, campaign survival, permission,
visibility policy or a live AIDE 2 transport. Reference pins, source paths and
license notices are in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
