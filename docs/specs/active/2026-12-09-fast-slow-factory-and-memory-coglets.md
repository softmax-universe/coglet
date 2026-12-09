---
status: active
owner: coglet
created: 2026-12-09
related:
  - docs/cogent-design/cognitive-architecture.md
  - docs/specs/active/2026-12-06-minecraft-skill-synthesis-factory-loop.md
  - coglets/fast-loop/README.md
---

# Fast Loop, Slow Loop, Factory & Memory Coglets Architecture

## 1. Problem & Measurable Target

Live trials running an embodied helper (CraftMax / Minecraft over AIDE 2) surfaced five recurring architectural failures when the three execution loops are blurred together:

1. **Factory overloaded as a live game worker:** Long in-world jobs (`build a castle`, `clear buildings`) were queued alongside internal engineering/documentation tasks (`Document CraftMax actuators in shared memory`), causing background housekeeping to hijack the user's HUD and chat.
2. **Missing Fast Loop router:** User requests and game events bypassed deterministic routing and hit an LLM turn directly, adding multi-second latency to simple reflexes (`stop`, `follow`, `come`) and causing `busy` collisions on a single physical body.
3. **No stateful world model:** Raw 16-block ray-traced `mc.state` observations gave the planner no persistent ground-plane, structure, or voxel memory — causing helpers to dig into flat terrain, place floating slabs, or mine their own structures.
4. **Contradictory active goals & invisible progress:** New user intents created competing active goals instead of reconciling against a single active mission, and multi-step slow-loop work lacked a structured progress contract (`done / total / unit`).
5. **Fragmented user-facing surfaces:** In-game ActionBar HUD, Minecraft chat (`OwnerTextGate`), Command Deck UI, and voice (PTT/full-duplex) each projected different state, leaking internal plumbing into chat or hiding follow-up questions behind strict allowlists.

Target: installed reflex dispatch completes in `<50ms` without an LLM turn or
remote-memory dependency; at most one mission and one body lease are active;
progress comes from action receipts; Factory has zero live mutation or self-apply
authority; every user-facing surface projects the same mission. These are
acceptance targets, not a claim that the FSF slices have shipped.

## 2. Black-Box Behavioral Contract & Edge Cases

The following application-level contracts use existing capability-scoped guest,
router, adapter and manage-port boundaries. They do not introduce new frozen wire
frames, ABI calls, grants or security authority; normative `spec/` and approved
ADRs retain precedence. Product-specific Minecraft bodies remain outside this repo.

### 2.1 Canonical Three-Loop Separation

| Layer | Responsibility | Never Does |
|---|---|---|
| **Fast Loop** (`coglets/fast-loop`, Router) | Sub-50ms deterministic event router & skill dispatcher for **all** live events (user requests + world observations/surprises). Executes installed reflexes/skills immediately; routes novel/multi-step intents to **Slow Loop**; emits `feature.request` on genuine capability gaps. | Never runs long multi-step LLM plans; never blocks `<50ms` reflexes on remote memory hops. |
| **Slow Loop** (App Coglet / Planner) | Owns goal reconciliation, multi-step in-world planning & execution using installed skills, tactical retry/recovery (`out_of_reach`, `occupied`, repositioning), and structured `IntentReport` progress updates (`working \| done \| failed \| needs_help`, `{done, total, unit}`, `question`). | Never bypasses Fast Loop body-lease custody; never spams Factory with ordinary tactical obstacles. |
| **Factory** (`coglets/factory`) | Purely an offline/background **ticket → tested `Candidate` patch** service (`ticket.submit` → build & test against simulator → `ticket.result`). Produces new skills and patches for Fast Loop, Slow Loop, or Memory Coglets. | **Never** mutates live game worlds directly; **never** applies its own patches (Optimizer applies/rolls back via the target coglet's manage port). |

### 2.2 Memory Coglets: World Model & Skill Library Boundary

Memory Coglets provide one uniform persistence, scoping (`coworld` / `general`), and shared-read contract (`memory.write` / `memory.query`) across Fast Loop, Slow Loop, and Factory — with a strict boundary between **data** and **executable code**:

#### Coworld-Scoped World Model Memory Coglet (`world-memory`)
- **Stored data:** Incremental 3D voxel occupancy diffs, inferred ground plane, named structures & bounding boxes, agent-placed block attribution log (matching `softmax:agent_blocks` / `placed/<cogent>.json` patterns, bounded per coworld), container/chest inventories, and claim/landmark coordinates.
- **Data flow:** Fast Loop writes compact world diffs from `mc.state` and action receipts via `memory.write`; Slow Loop queries it via `memory.query` before planning (e.g. computing `target_voxels - current_voxels` or distinguishing freestanding buildings from ground); Factory reads snapshots to seed simulator test arenas.
- **Latency guard:** Colocate `world-memory` on the local hub with a small synchronous read-through cache inside Fast Loop so `<50ms` reflexes never stall on async queries.

#### Skill Library Split (Data in Memory Coglet vs. Code via Manage Port)
- **Skill Memory Coglet (`skill-memory`, pure data):**
  - **Catalog & retrieval index:** Skill IDs, one-line descriptions, parameter schemas, required capability gates (`requires: ["mc.place", "mc.goto"]`), and Voyager-style verified pass/fail run evidence so Slow Loop retrieves only the top relevant skills per intent.
  - **Declarative skills:** Architectural voxel blueprints (houses, bridges, towers, castles), block palettes, and crafting recipe graphs — pure data that can be authored/updated via `memory.write` without rebuilding Wasm.
  - **Live `set_aside` registry:** Stores sidelined skill/policy IDs (`{skill_id, version, reason, set_aside_at, rollback_version?}`) so a misbehaving Factory-compiled skill or policy can be disabled immediately without waiting for a new Factory build.
- **Managed Coglet Packages (executable code):**
  - Procedural skills with deterministic control loops (`build`, `haul`, `mine`, `clear_area`) remain sandboxed Wasm admitted through R3 + Optimizer manage-port patching (`Candidate` → apply/rollback). After applying a patch, the Optimizer updates `skill-memory` with the new skill's schema and verification record.

### 2.3 Core Control Contracts

1. **Body-Lease Preemption (`Pause / Preempt / Resume`):**
   - Fast Loop owns the single-body lease. When a high-priority reflex (`stop`, `come here`, hazard avoidance) arrives while Slow Loop is executing a multi-step plan, Fast Loop transitions Slow Loop's active cursor to `paused`, runs the reflex, and either resumes from the last verified state or hands back `preempted` for reconciliation.
2. **Goal Reconciliation State Machine:**
   - Every incoming `UserIntent` is reconciled against the single active mission as one of `extend`, `preempt_pause`, `replace`, or `query`. `replace` atomically drops the prior mission and cancels its unfinished sub-tasks; contradictory active goals cannot coexist.
3. **Structured Progress Contract on `IntentReport`:**
   - Slow Loop emits `progress: { done, total, unit, phase }` alongside `IntentReport` (`working | done | failed | needs_help`), updated from authoritative action receipts (`evidence.changed` / `cleared` / `placed` / `collected`) rather than UI heuristics.
4. **Escalation Boundary (Tactical vs. Capability Gap):**
   - Transient/spatial world failures (`out_of_reach`, `occupied`, missing materials) trigger tactical recovery inside Slow Loop.
   - Only deterministic missing ops, missing reusable skills, or repeated policy surprises file a `feature.request` → Optimizer `ticket.submit` to Factory.
5. **Expected-Result Verification & No-Repeat-on-Surprise (Loopy `S6`/`S9`/`S10`):**
   - Every world-mutating op or skill invocation declares a structured `ExpectedDelta` against `world-memory` (e.g., expected block/region delta, inventory change, or target position) before execution and verifies it immediately against the receipt + `world-memory` snapshot.
   - On a **surprise** (expected delta not borne out by the receipt/world state), Fast Loop records the surprise and **forbids blind repetition** of the identical `(op, args, state_hash)` — escalating immediately to Slow Loop tactical re-planning (or filing a Factory ticket after repeated structural surprises).
6. **Instant Skill/Policy Set-Aside & Rollback (Loopy `S34`):**
   - When a Factory-compiled skill or Fast Loop policy causes repeated surprises, safety refusals, or zero-progress churn, Fast/Slow Loop can immediately mark `(skill_id, version)` as **`set_aside`** in `skill-memory` (with reason), forcing execution to fall back to Slow Loop reasoning or roll back to the previous known-good revision via the manage port — without waiting for a fresh Factory build.
7. **Periodic Goal-Serving Watchdog ("Still Serving Goal #1?", Loopy `§24`):**
   - A lightweight watchdog evaluates whether recent actions are actually advancing the top reconciled mission by checking authoritative `world-memory` / `IntentReport` progress counters over a rolling window (e.g. `N` steps or `M` seconds).
   - If actions succeed individually yet net goal progress stays flat (or `does_not_serve` repeats 3×), the watchdog triggers a wider audit that can (a) set aside the offending skill/policy, (b) trigger goal re-evaluation/reconciliation, or (c) file a full-budget Factory repair ticket with the episode trace.
8. **Unified `Face` Multi-Surface Projection (Thin Client, Server-Owned Gateway):**
   - Following Pomme's thin-client boundary (`pomme-softmax`), the game client holds no brain or cogent chat state; one server-side `Face` projection renders the same `IntentReport` appropriately per surface:
     - **In-game HUD:** 1-line active intent + `(pct% · done/total)` (never raw tool names or background doc tasks).
     - **In-game chat / Voice (PTT & Full-Duplex):** Concise natural replies and follow-up questions (speech-only barge-in decoupled from active in-world jobs).
     - **Command Deck:** Compact 3-loop status strip (`Fast | Slow | Factory`) + expandable inspector tabs + live chat.
     - **Optional Spatial Overlay (`softmax:agent_blocks`):** Server emits `world-memory` agent-placed block attribution so thin clients like Pomme can outline agent-built blocks (`F7`).

### 2.4 Observable Acceptance Scenarios

Required invariants (future slice acceptance):

- **FSF-1 routing/custody:** Submit an installed `stop` reflex, a novel multi-step
  intent and a hazard observation through the live guest entry point. The installed
  reflex dispatches in `<50ms` with zero LLM calls, even while remote memory is
  unavailable; novel work goes to Slow Loop. During an active Slow Loop action,
  inject `come here`: observe pause/preempt before reflex actuation, no overlapping
  body actions, then resume only from the last verified step or report `preempted`
  for reconciliation. `out_of_reach`, `occupied` and missing materials produce
  tactical recovery, not Factory tickets; a missing op/skill produces
  `feature.request` for Optimizer ticketing.
- **FSF-2 world/skill memory:** Write two incremental voxel diffs plus ground,
  structure, inventory and landmark data for coworld A; query the combined state
  and distinguish ground from structures. Query coworld B and observe no A data.
  With only `mc.goto` available, top-K retrieval excludes skills requiring
  `mc.place` and retains verification evidence. Round-trip a blueprint, palette
  and recipe as data without changing installed executable code. Local cached
  reads remain synchronous when the remote query path is unavailable.
- **FSF-3 mission/progress/Factory:** Exercise `extend`, `preempt_pause`, `replace`
  and `query` on one mission. Replacement cancels unfinished old sub-tasks and
  leaves only the new mission active; querying does not start another job.
  Given a target of ten blocks and receipts confirming three placements, report
  `{done: 3, total: 10, unit: "blocks", phase: "placing"}`; no receipt means no
  fabricated progress. Submit an engineering ticket and observe a simulator-tested
  `Candidate` in `ticket.result`, never a live world action or self-applied patch.
- **FSF-4 surfaces:** Feed one active-mission `IntentReport` and `FeatureUpdate`
  stream to Face: HUD shows one intent line with `30% · 3/10`, chat/voice can ask
  a concise follow-up, and Command Deck shows `Fast | Slow | Factory`, inspector
  tabs and live chat. Inject background documentation work: it never replaces
  the user's HUD intent or leaks raw tool names. Speech barge-in stops speech
  without cancelling the active in-world job.
- **FSF-5 controls retained from the approved extension:** A receipt/snapshot
  mismatch records a surprise and blocks the identical `(op, args, state_hash)`
  retry, routing to tactical re-planning. Setting aside `(skill_id, version)`
  prevents its next dispatch and permits Slow Loop fallback or Optimizer-managed
  rollback without a new build. Successful actions with flat mission progress
  over the configured rolling window (or three `does_not_serve` signals) trigger
  the wider audit. Agent-block attribution stays bounded and coworld-isolated;
  its read/event hook supports optional thin-client overlays, not client brains.

Suggested mechanism: deterministic offline drivers record emitted effects, body
lease/cursor transitions, memory results and surface output. Use an injected
unavailable memory transport and LLM-call counter for reflex tests; measure the
local dispatch interval separately from network/body completion. Existing locks,
grants and patch admission remain authoritative; memory labels alone grant nothing.

### 2.5 Non-Goals

- No changes to frozen protocols, `spec/`, manifests or workflows in this docs repair.
- No new live-world authority for Factory, executable installation via
  `memory.write`, remote-memory dependency on the reflex path, or client-side brain.
- No new ADR, lint waiver, duplicate implementation cards or claim that the
  documentation gates below prove FSF runtime behavior or real-Mac/voice deployment.

## 3. Executable Acceptance / Blind-Check Command

Run these **existing documentation gates** from the repository root:

```sh
repopt doctor . --run-probes --quiz --notes-warn-only
python3 scripts/check_structure.py
bash scripts/check-assets.sh
lychee --offline --include-fragments --no-progress docs/specs/active/2026-12-09-fast-slow-factory-and-memory-coglets.md
```

Doctor must pass all probes, including `active_specs_contract_lint`; none may be
waived. These checks validate repository/document structure, not implementation
of the behavioral scenarios above.

**Future executable acceptance, not implemented/passing evidence:** the existing
FSF owners must add the following named integration-test targets in their owned
directories. Each target must execute assertions for its corresponding scenarios
in §2.4 through public entry points (not just private helpers), and exit nonzero
on violation. The commands deliberately select explicit test targets: a missing
target must fail, never count a zero-test filtered run as proof. Target names here
are acceptance names to implement, not assertions that those files already exist.

```sh
# FSF-1: routing, <50ms/zero-LLM local dispatch, lease preemption and escalation
cargo test --locked -p coglet-fast-loop-reference --test fsf_routing_preemption
# FSF-2: incremental world data, coworld isolation, gated retrieval, data-only skills/cache
cargo test --locked --manifest-path coglets/memory/Cargo.toml --test fsf_world_skill_memory
# FSF-3: reconciliation + receipt progress, then Factory patch-only isolation
cargo test --locked --manifest-path coglets/fast-loop-work/Cargo.toml --test fsf_mission_progress
cargo test --locked --manifest-path coglets/factory/Cargo.toml --test fsf_patch_only
# FSF-4: shared stream, per-surface output, housekeeping and barge-in isolation
cargo test --locked --manifest-path coglets/face/Cargo.toml --test fsf_surface_projection
# FSF-5: surprise, set-aside/rollback, watchdog and bounded attribution integration
cargo test --locked -p coglet-fast-loop-reference --test fsf_safety_controls
```

Each implementation PR must record actual test names, nonzero test counts and
results for its exact head. Passing the documentation gates does not satisfy
these future tests, and existing unrelated counter/memory tests are not substitutes.

## 4. Subsystem Touch-Set

This repair owns only this Markdown file in `spec_docs`. Implementation ownership
below comes from the existing FSF cards; it is not permission to expand this PR.
Subsystem names refer to `.repopt/repo-loop.yaml`.

| Slice / existing owner card | Owned implementation touch-set | Subsystem / coordination |
|---|---|---|
| FSF-1 `t_7a38d5a502b04b1b` | `coglets/fast-loop/`: routing, body custody, escalation and offline tests | `wasm_guests` |
| FSF-2 `t_ccec397e87564019` | `coglets/memory/`, `hosted-memory/`: world/skill data and local cache | `wasm_guests`; `hosted-memory/` is an explicit card-owned path outside the manifest's named globs, not a new subsystem |
| FSF-3 `t_b8403a80c2f641ef` | `coglets/fast-loop-work/`, `coglets/factory/`: reconciler, progress and patch-only service | `wasm_guests` |
| FSF-4 `t_9a20eee9118b438c` | `coglets/face/`: unified projection and surface tests | `wasm_guests` |
| FSF-5 `t_ca1a6ffc47614d48` | `coglets/fast-loop/`, Slow Loop bridge in `coglets/fast-loop-work/`, `coglets/memory/`, `hosted-memory/`: approved safety/attribution extension | `wasm_guests` plus explicit hosted path; coordinate with FSF-1/2/3 owners |

No shared root `Cargo.toml`, workflow, `conformance/` layout, normative `spec/`,
manifest or ADR changes are required by this repair. Future implementation that
needs a shared-file edit must coordinate with its owner under Ground Rule 7;
product adapters and optional client overlay rendering remain outside this slice.

## 5. Decomposition Slices

Reuse the existing owner cards in §4; do not create duplicate implementation,
review or proof cards. FSF-1 and FSF-2 are independent foundations; FSF-3 consumes
FSF-1 custody, FSF-4 consumes FSF-3 reports, and FSF-5 consumes FSF-2/3 memory and
progress. These are implementation/landed-contract dependencies, never live daemon
or app-release gates. Each owner ships one cohesive tested PR through independent
inline review, exact-head required CI and the merge queue (≤1,500 changed LOC).
The approved slices remain below; ExpectedDelta, attribution and live set-aside
additions mentioned under FSF-1/2 are delivered by the existing FSF-5 extension
owner, not retroactively added to the original FSF-1/2 cards.

1. **Slice FSF-1 (`coglets/fast-loop/`):** Add Fast Loop event-routing, single-body lease preemption (`pause / preempt / resume`), `ExpectedDelta` postcondition verification with no-repeat-on-surprise escalation, and tactical-vs-capability escalation hooks with deterministic offline tests.
2. **Slice FSF-2 (`coglets/memory/` + `hosted-memory/`):** Define and implement the coworld-scoped `world-memory` schema (incremental voxel/structure/ground-plane diffs, bounded agent-placed block attribution log, local read-through cache) and `skill-memory` catalog/retrieval index + declarative blueprint store + live `set_aside` registry.
3. **Slice FSF-3 (Slow Loop + `IntentReport`):** Implement the single-mission goal reconciler (`extend | preempt_pause | replace | query`), structured `progress: {done, total, unit, phase}` on `IntentReport`, and remove live world-mutation tools from Factory workers so Factory strictly returns tested `Candidate` patches.
4. **Slice FSF-4 (`coglets/face/`):** Unify multi-surface `Face` projection (in-game HUD, chat, Command Deck, and PTT/full-duplex voice with speech-only barge-in) consuming `IntentReport` and `FeatureUpdate`.
5. **Slice FSF-5 (Watchdog & Instant Set-Aside / Rollback):** Implement the periodic goal-serving watchdog (`world-memory`-backed progress stall/drift detection over rolling windows), automatic `set_aside` enforcement in Fast/Slow Loop (falling back to Slow Loop reasoning on sidelined skills), and manage-port rollback + full-budget Factory ticket escalation.
