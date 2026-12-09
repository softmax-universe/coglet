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

## 1. Problem & Motivation

Live trials running an embodied helper (CraftMax / Minecraft over AIDE 2) surfaced five recurring architectural failures when the three execution loops are blurred together:

1. **Factory overloaded as a live game worker:** Long in-world jobs (`build a castle`, `clear buildings`) were queued alongside internal engineering/documentation tasks (`Document CraftMax actuators in shared memory`), causing background housekeeping to hijack the user's HUD and chat.
2. **Missing Fast Loop router:** User requests and game events bypassed deterministic routing and hit an LLM turn directly, adding multi-second latency to simple reflexes (`stop`, `follow`, `come`) and causing `busy` collisions on a single physical body.
3. **No stateful world model:** Raw 16-block ray-traced `mc.state` observations gave the planner no persistent ground-plane, structure, or voxel memory — causing helpers to dig into flat terrain, place floating slabs, or mine their own structures.
4. **Contradictory active goals & invisible progress:** New user intents created competing active goals instead of reconciling against a single active mission, and multi-step slow-loop work lacked a structured progress contract (`done / total / unit`).
5. **Fragmented user-facing surfaces:** In-game ActionBar HUD, Minecraft chat (`OwnerTextGate`), Command Deck UI, and voice (PTT/full-duplex) each projected different state, leaking internal plumbing into chat or hiding follow-up questions behind strict allowlists.

## 2. Canonical Three-Loop Separation

| Layer | Responsibility | Never Does |
|---|---|---|
| **Fast Loop** (`coglets/fast-loop`, Router) | Sub-50ms deterministic event router & skill dispatcher for **all** live events (user requests + world observations/surprises). Executes installed reflexes/skills immediately; routes novel/multi-step intents to **Slow Loop**; emits `feature.request` on genuine capability gaps. | Never runs long multi-step LLM plans; never blocks `<50ms` reflexes on remote memory hops. |
| **Slow Loop** (App Coglet / Planner) | Owns goal reconciliation, multi-step in-world planning & execution using installed skills, tactical retry/recovery (`out_of_reach`, `occupied`, repositioning), and structured `IntentReport` progress updates (`working \| done \| failed \| needs_help`, `{done, total, unit}`, `question`). | Never bypasses Fast Loop body-lease custody; never spams Factory with ordinary tactical obstacles. |
| **Factory** (`coglets/factory`) | Purely an offline/background **ticket → tested `Candidate` patch** service (`ticket.submit` → build & test against simulator → `ticket.result`). Produces new skills and patches for Fast Loop, Slow Loop, or Memory Coglets. | **Never** mutates live game worlds directly; **never** applies its own patches (Optimizer applies/rolls back via the target coglet's manage port). |

## 3. Memory Coglets: World Model & Skill Library Boundary

Memory Coglets provide one uniform persistence, scoping (`coworld` / `general`), and shared-read contract (`memory.write` / `memory.query`) across Fast Loop, Slow Loop, and Factory — with a strict boundary between **data** and **executable code**:

### 3.1 Coworld-Scoped World Model Memory Coglet (`world-memory`)
- **Stored data:** Incremental 3D voxel occupancy diffs, inferred ground plane, named structures & bounding boxes, agent-placed block attribution log (matching `softmax:agent_blocks` / `placed/<cogent>.json` patterns, bounded per coworld), container/chest inventories, and claim/landmark coordinates.
- **Data flow:** Fast Loop writes compact world diffs from `mc.state` and action receipts via `memory.write`; Slow Loop queries it via `memory.query` before planning (e.g. computing `target_voxels - current_voxels` or distinguishing freestanding buildings from ground); Factory reads snapshots to seed simulator test arenas.
- **Latency guard:** Colocate `world-memory` on the local hub with a small synchronous read-through cache inside Fast Loop so `<50ms` reflexes never stall on async queries.

### 3.2 Skill Library Split (Data in Memory Coglet vs. Code via Manage Port)
- **Skill Memory Coglet (`skill-memory`, pure data):**
  - **Catalog & retrieval index:** Skill IDs, one-line descriptions, parameter schemas, required capability gates (`requires: ["mc.place", "mc.goto"]`), and Voyager-style verified pass/fail run evidence so Slow Loop retrieves only the top relevant skills per intent.
  - **Declarative skills:** Architectural voxel blueprints (houses, bridges, towers, castles), block palettes, and crafting recipe graphs — pure data that can be authored/updated via `memory.write` without rebuilding Wasm.
  - **Live `set_aside` registry:** Stores sidelined skill/policy IDs (`{skill_id, version, reason, set_aside_at, rollback_version?}`) so a misbehaving Factory-compiled skill or policy can be disabled immediately without waiting for a new Factory build.
- **Managed Coglet Packages (executable code):**
  - Procedural skills with deterministic control loops (`build`, `haul`, `mine`, `clear_area`) remain sandboxed Wasm admitted through R3 + Optimizer manage-port patching (`Candidate` → apply/rollback). After applying a patch, the Optimizer updates `skill-memory` with the new skill's schema and verification record.

## 4. Core Control Contracts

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

## 5. Decomposed Implementation Slices

1. **Slice FSF-1 (`coglets/fast-loop/`):** Add Fast Loop event-routing, single-body lease preemption (`pause / preempt / resume`), `ExpectedDelta` postcondition verification with no-repeat-on-surprise escalation, and tactical-vs-capability escalation hooks with deterministic offline tests.
2. **Slice FSF-2 (`coglets/memory/` + `hosted-memory/`):** Define and implement the coworld-scoped `world-memory` schema (incremental voxel/structure/ground-plane diffs, bounded agent-placed block attribution log, local read-through cache) and `skill-memory` catalog/retrieval index + declarative blueprint store + live `set_aside` registry.
3. **Slice FSF-3 (Slow Loop + `IntentReport`):** Implement the single-mission goal reconciler (`extend | preempt_pause | replace | query`), structured `progress: {done, total, unit, phase}` on `IntentReport`, and remove live world-mutation tools from Factory workers so Factory strictly returns tested `Candidate` patches.
4. **Slice FSF-4 (`coglets/face/`):** Unify multi-surface `Face` projection (in-game HUD, chat, Command Deck, and PTT/full-duplex voice with speech-only barge-in) consuming `IntentReport` and `FeatureUpdate`.
5. **Slice FSF-5 (Watchdog & Instant Set-Aside / Rollback):** Implement the periodic goal-serving watchdog (`world-memory`-backed progress stall/drift detection over rolling windows), automatic `set_aside` enforcement in Fast/Slow Loop (falling back to Slow Loop reasoning on sidelined skills), and manage-port rollback + full-budget Factory ticket escalation.
