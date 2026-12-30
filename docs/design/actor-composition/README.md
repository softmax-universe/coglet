# From `Actor` & `Coglet` to `AthenaLane`: Consolidated 15-Block Interface Architecture

> [!NOTE]
> **Interactive HTML Specification**: Open [coglet-athena-lane-architecture.html](./coglet-athena-lane-architecture.html) for the sticky left Tree-View side panel (`Level 0` → `Level 5`, 15 building blocks), spacious clickable subcomponent-to-output SVG schematics, inlined wire contracts, live `ManagedCell` probation simulator, interactive `EconomicsLedger & ValueEvaluator` simulator, `SelfOptimizing` multi-coglet cohort simulator, and 5-scenario `AthenaLane` end-to-end flow tracer.

![Consolidated 15-Block Interface and Class Hierarchy Overview](./diagrams/hierarchy_overview.png)

## Relationship to `coglet-types`, `coglet-runtime`, `Surface02`, and `sdk/*`

`crates/coglet-actors` provides the **engine-agnostic Level 0–4 typed Actor and Coglet composition calculus** implemented in this repository:

- **Level 0 (`actor`, `cell`, `adapter`)**: `Actor`, `ManagedCell<A>`, `Coglet`, `Manifest`, `StepBudgets`, validated 64-hex `CodeTreeHash`, `LeafPatchEnvelope`, `RevisionState::{Stable, Probation}`, and bidirectional `Adapter` capability grants.
- **Level 1 (`worker`, `memory`)**: Steerable multi-turn `Worker` + 3-stage prefix-preserving `ContextCompactor` and role-enforced `MemoryCoglet`.
- **Level 2 (`router`, `group`)**: `Presence`-aware `Router` (hop-capped `CellMail`, zero guest patch authority) and `CogletGroup<MIn, MOut>` (exception/lease supervision, heterogeneous `MemberCell`, and reversible `GroupPatchEnvelope`).
- **Level 3 (`economics`, `evaluator`)**: `EconomicsLedger` (`0`-hop `CostSnapshot::quote()`, `ProvenComplete` actuals calibration, two-horizon lineage credit, append-only pop-quiz rotation) and blind `+24h` soak `ValueEvaluator`.
- **Level 4 (`optimizing`)**: `SelfOptimizing<G, Grad>` (`CoWForkable`-only `CanaryCohort` trials and coupled `RollbackGroupToLkg` on probation faults or alarms).

**Clean Layering & Orthogonality**:
1. **Pure-Rust Leaf Crate (`0` internal `coglet-*` dependencies)**: Enforced by `scripts/check_structure.py` (see [docs/structure.md](../../structure.md)), `crates/coglet-actors` depends on zero internal `coglet-*` crates and zero C/WAMR bindings.
2. **Complementary to `coglet-types`, `coglet-runtime`, `Surface02`, and `sdk/*`**: `coglet-types` and `spec/` remain the canonical source of truth for frozen CBOR/CDDL wire contracts, `Surface02` adapter transport, and WAMR guest ABI boundaries ([coglets-and-runtime.md](../../cogent-design/coglets-and-runtime.md)). `coglet-actors` neither replaces nor duplicates `coglet-types` wire schemas: applications can compose `coglet-actors` pure-Rust actors directly in-process (such as repository-lane coordinators like Level-5 `AthenaLane` in product repos) **or** wrap `Surface02` / WAMR leaf guests inside `ManagedCell<A>` and `CogletGroup` supervision hierarchies.

---

## Level 0 — Core Runtime & Capability Substrate

![Level 0: Actor, ManagedCell (Coglet), and Bidirectional Adapters](./diagrams/level0_core_substrate.png)

### 0.1 `Actor` — Pure Event Reactor

#### Function
`Actor` is the foundational workload interface at Level 0: a deterministic, non-blocking event handler that processes batches of recorded events — sibling messages, unsolicited external **`AdapterEvent`s**, **`ReadReply`** snapshots, asynchronous **`ActionOutcome`s**, admission refusals (**`ActionRejected`**), routing refusals (**`MessageUndelivered`**), **`LlmReply`** turns, and one-shot **`Timer`s**. Any `Actor` can **raise `Alarm`s** (non-fatal alerts emitted inside `Ok(Effects<Out>)` while the step commits normally) or **raise an `ActorException`** (`Err(ActorException)`, aborting uncommitted step `/data` mutations and staged effects and escalating to its supervising **`CogletGroup`**).

#### Interfaces, Subcomponent → Output Attribution & Inlined Wire Protocol
| Subcomponent / Branch | Inputs Consumed | Outputs / Effects Produced |
|---|---|---|
| `handle()` → `Ok(Effects.outputs)` | `Event<EventPayload<In>>` batch + `/code` + `/data` | `Vec<Out>` (typed messages carried by `Router` to sibling or peer Coglets) |
| `handle()` → `Ok(Effects.adapter_* / llm / timers)` | Granted `Adapter` capabilities + built-in ABI | `Vec<AdapterRead>`, `Vec<AdapterAction>`, `Vec<LlmRequest>`, `Vec<TimerRequest>` |
| `handle()` → `Ok(Effects.alarms & telemetry)` | Degraded thresholds, step usage & cache hits, `LineageCtx` | `Vec<Alarm>` (step commits normally) + `Vec<Telemetry>` (`UsageMetric`, `AuditLog`) |
| `handle()` → `Err(ActorException)` | Invariant violation, corrupt state, step budget breach | `Err(ActorException)` (aborts uncommitted `/data` writes & staged effects → supervisor) |

```rust
/// Runtime-stamped sender identity (never forgeable inside guest payloads; None for Adapter/Timer/LLM wakes):
pub struct AuthenticatedSender {
    pub addr: CogAddr,
    pub role: RoleTag,          // Operator | Steward | Coordinator | Builder | Verifier | Replenisher | Judge
    pub lane: Option<LaneId>,
}

pub struct Event<P> {
    pub event_id: EventId,
    pub step: u64,          // monotonically increasing per-cell step counter
    pub logical_time: u64,  // runtime-supplied deterministic timestamp (ms)
    pub seed: u64,          // deterministic per-step ID / PRNG derivation seed
    pub sender: Option<AuthenticatedSender>,
    pub payload: P,
}

pub enum EventPayload<In> {
    Msg(In),
    /// Unsolicited inbound event pushed by a granted external Adapter:
    AdapterEvent {
        adapter: AdapterId,
        capability: CapName,
        event_name: String,
        payload: AdapterValue,
    },
    /// Bounded snapshot reply to a staged side-effect-free AdapterRead (observe):
    ReadReply {
        correlation_id: CorrId,
        snapshot: u64,
        result: Result<AdapterValue, AdapterError>,
    },
    /// Asynchronous terminal outcome (`event kind="action.outcome"`) of an admitted AdapterAction:
    ActionOutcome {
        action_id: ActionId,
        correlation_id: CorrId,
        result: Result<AdapterValue, AdapterError>,
    },
    /// Immediate admission refusal (`runtime.action_rejected`) when Adapter::act() rejects a staged action:
    ActionRejected {
        action_id: ActionId,
        correlation_id: CorrId,
        error: AdapterError,
    },
    /// Router delivery refusal when an addressed target Coglet cannot be reached:
    MessageUndelivered {
        target: CogAddr,
        correlation_id: Option<CorrId>,
        reason: String,
    },
    LlmReply {
        request_id: ReqId,
        correlation_id: CorrId,
        reply: Result<LlmTurn, LlmError>,
    },
    Timer {
        timer_id: TimerId,
        logical_at: u64,
    },
}

/// Domain-neutral causal attribution context carried across steps, memory ops, and telemetry:
pub struct LineageCtx {
    pub lineage_id: Option<String>,  // e.g. task / cohort ID for end-to-end cost & value join
    pub variant_tag: Option<String>, // e.g. "lkg:18" | "canary:19"
}

pub enum SpendProvenance {
    ProvenComplete    { gateway_receipts: u32 },
    IncompleteUnknown { reason: String }, // unknown spend is NEVER coerced to $0.00!
}

pub struct Usage {
    pub tokens_in: u64,              // total prompt tokens billed/processed
    pub cached_tokens_in: u64,       // prefix-cache hit subset of tokens_in (3-5x cheaper)
    pub tokens_out: u64,
    pub micro_usd: Option<u64>,      // None when unmetered
    pub active_work_ms: u64,         // excludes queue / wait park duration
    pub provenance: SpendProvenance,
}

impl Usage {
    pub fn cache_hit_ratio(&self) -> f32 {
        if self.tokens_in == 0 { 0.0 } else { (self.cached_tokens_in as f32) / (self.tokens_in as f32) }
    }
}

pub struct Alarm {
    pub source: CogAddr,
    pub severity: AlarmSeverity, // Info | Warning | Critical
    pub kind: AlarmKind,
    pub summary: String,
}

pub struct ActorException {
    pub kind: ExceptionKind, // InvariantViolation | CorruptState | AdapterContractBreach | StepTimeout | WasmTrap | OutOfMemory
    pub message: String,
    pub retryable: bool,
}

pub enum Telemetry {
    UsageMetric {
        lineage: LineageCtx,
        coglet_id: CogletId,
        code_rev: CodeTreeHash,  // 64-hex coglet-fs /code hash
        usage: Usage,
    },
    AuditLog {
        level: LogLevel,
        message: String,
        fields: BTreeMap<String, Value>,
    },
}

pub struct Effects<Out> {
    pub outputs: Vec<Out>,
    pub alarms: Vec<Alarm>,
    pub adapter_reads: Vec<AdapterRead>,
    pub adapter_actions: Vec<AdapterAction>,
    pub llm_requests: Vec<LlmRequest>,
    pub timers: Vec<TimerRequest>,
    pub telemetry: Vec<Telemetry>,
}

pub trait Actor {
    type In;
    type Out;

    fn handle(
        &mut self,
        events: &[Event<EventPayload<Self::In>>],
        ctx: &mut StepContext,
    ) -> Result<Effects<Self::Out>, ActorException>;
}
```
- **Deterministic Replay Closure**: Every staged call ID derives deterministically from `(seed, step, call_index)`, and every inbound event/reply/refusal is journaled before inbox delivery so offline replay uses **zero** live `Adapter` or LLM I/O.

---

### 0.2 `ManagedCell<A>` & `Coglet` — Manifest Admission, Leaf `/code` Patching & Probation Cradle

#### Function
A **`Coglet`** is any runtime unit that registers a declarative **`Manifest`**, steps events transactionally via **`step()`**, and exposes a typed manage-port **`patch(Self::Patch)`** operation outside guest `Actor::handle()`. **`ManagedCell<A: Actor>`** is the leaf `Coglet` implementation: it hosts an `Actor` inside isolated `/code` (`64-hex` `CodeTreeHash`, distinct from `40-hex` Git/CAOS OIDs), `/data`, and `/logs` storage, intersects `Manifest` requests against active `Adapter` grants, enforces per-step `StepBudgets`, and applies leaf `/code` `LeafPatchEnvelope`s (`PromoteCandidate | ConfirmProbation | RollbackToLkg`) strictly **between serialized steps** (leaving group membership mutations cleanly to Level-2 `CogletGroup`, with zero raw CBOR hacks at Level 0).

#### Interfaces, Subcomponent → Output Map & Probation State Machine
| Subcomponent / Entrypoint | Inputs Consumed | Outputs Produced |
|---|---|---|
| `manifest()` & Step Budget Guard | `/code/manifest.cbor` + `StepBudgets` | Capability/event subscription table; `Err(CellException { StepTimeout \| OutOfMemory })` on breach |
| `step(events)` (`Actor` Runner & Trap Sandbox) | `Event<EventPayload<A::In>>` | `Ok(Effects<A::Out>)` (commits `/data` + `alarms`) **or** `Err(CellException)` (discards uncommitted writes/effects) |
| `patch(PromoteCandidate)` | `LeafPatchEnvelope` (`expected_base`, `64-hex` `CodeTreeHash`) | `Ok(RevisionState::Probation { active_rev: R1, lkg_rev: R0 })` **or** `Err(PatchAlarm)` |
| `patch(ConfirmProbation \| RollbackToLkg)` | `LeafPatchEnvelope` (`expected_generation`) | `Ok(RevisionState::Stable { active_rev: R1 })` **or** `Ok(RevisionState::Stable { active_rev: R0 })` (`lkg_rev` preserved) |

```rust
/// 64 lowercase hex characters hashing /code in coglet-fs (never aliased with 40-hex Git CommitSha / GitTreeOid).
pub struct CodeTreeHash(pub String);
pub struct CogAddr(pub String); // e.g. "cog://athena/vulcan/execution_group/memory"

pub struct StepBudgets {
    pub max_time_us: u64,
    pub max_memory_bytes: u64,
    pub max_compute_fuel: u64,
    pub max_events_per_step: u32,
}

pub struct Manifest {
    pub id: CogletId,
    pub subscribes: Vec<String>,   // AdapterEvent topics intersected against Adapter::grants()
    pub needs: Vec<CapName>,       // required Adapter capabilities & sibling message ports
    pub owns: Vec<ResourceName>,   // exclusive single-owner resources
    pub budgets: StepBudgets,
}

pub enum LeafPatchAction {
    PromoteCandidate { expected_base: CodeTreeHash, code_tree: CodeTreeHash },
    ConfirmProbation { expected_generation: u64 },
    RollbackToLkg    { expected_generation: u64, reason: String },
}

pub struct LeafPatchEnvelope {
    pub generation: u64,     // strictly monotonic uint64; rollback is generation + 1, never a rewind
    pub action: LeafPatchAction,
}

pub enum RevisionState {
    Stable    { active_rev: CodeTreeHash },
    Probation { active_rev: CodeTreeHash, lkg_rev: CodeTreeHash },
}

pub struct CellException {
    pub source: CogAddr,
    pub state: RevisionState,
    pub exception: ActorException,
}

pub trait Coglet {
    type In;
    type Out;
    type Patch; // LeafPatchEnvelope on ManagedCell; overridden by CogletGroup & SelfOptimizing

    fn manifest(&self) -> &Manifest;
    fn step(&mut self, events: &[Event<EventPayload<Self::In>>])
        -> Result<Effects<Self::Out>, CellException>;
    fn patch(&mut self, env: Self::Patch) -> Result<RevisionState, Alarm>;
}

pub struct ManagedCell<A: Actor> { /* manifest, state, generation, /code, /data, /logs, actor: A */ }
impl<A: Actor> Coglet for ManagedCell<A> {
    type In = A::In;
    type Out = A::Out;
    type Patch = LeafPatchEnvelope;
    /* manifest + step + patch */
}
```
- **Expand-Then-Contract `/data` Probation Invariant**: `patch()` swaps `/code` only. While `state == RevisionState::Probation { active_rev: R1, lkg_rev: R0 }`, candidate `R1` **must** write backward-compatible `/data` records readable by `R0` (deferring destructive schema contractions until `ConfirmProbation`). Thus `RollbackToLkg` restores `R0` `/code` against `R0`-readable `/data` with zero `CorruptState` traps.

---

### 0.3 `Adapter` — Bidirectional Capability Boundary to External Systems

#### Function
An **`Adapter`** connects Coglets to **any external app, device, game, UI, model sidecar, compute pool, database, or API** — pushing unsolicited external happenings in (**events**), returning bounded state snapshots (**observations / reads**), executing authorized two-phase mutations (**actions**), and enforcing **capabilities, epoch-fenced grants, and a local `kill` off-switch**.

- **General App, Device & Model Adapters**: e.g., **`MinecraftAdapter`**, **`PdfViewerAdapter`**, or **`DecideAdapter`** (`decide.ask` System-One calibrated typed choice/score/probability evaluator).
- **The 6 `Adapter`s Powering an `AthenaLane`**:
  1. **`OperatorAdapter`**: Connects Athena's Web/Desktop (`Hermes.app`), iOS (`Relay`), and MCP UIs + Attention Inbox — pushes David's tasks, lane chat, `Presence` focus changes, `< 50ms` `Steer`/`Cancel` signals, `AskDecision`s, and `OperatorFeedback` in as `AdapterEvent`s, and enforces the strict 4-schema outbound human ask firewall on `CreateAsk` actions.
  2. **`GitAdapter`**: Pushes GitHub `pull_request`, `check_suite`, `merge_group`, and `push` (including post-merge revert & `.repopt/` change detection) webhook `AdapterEvent`s in (`0` polling crons), serves `.repopt/` file observations, and executes diff `path_fences` checks, `ExactHeadSquash` single-merger squash-merges, and native `GithubMergeQueue` (`merge_group`) enqueues.
  3. **`CaosAdapter`**: Drives content-addressed CAOS sessions and tool evaluations (`caosd`) behind `CaosHostProfileFirewall`, returning `40-hex` `CommitSha` / `GitTreeOid` outputs.
  4. **`PacerAdapter`**: Pushes **both** `llm-gateway` `/v1/pacing` LLM headroom (`headroom`, `build_headroom_ratio`, `max_paced_concurrency`, `interactive_floor: 0.20`, `background_shed_threshold: 0.30`) **and** fleet `lease_broker` capability tag slot availability (`{"linux"}`, `{"runtime:caos-daveey", "caos:linux"}`, `{"runtime:caos-daveey", "caos:macos"}`, `{"runtime:caos-daveey", "caos:iphone-paired"}`, `{"macos", "device:iphone-paired"}`), authoritative metered spend receipts, and `vmalert` `/v1/alerts` transitions in as `AdapterEvent`s.
  5. **`StorageAdapter`**: Executes domain-level ACID SQL store actions against single-writer operational stores (`WorkEngineStore` and schema-isolated `ShipyardStore`).
  6. **`FactoryAdapter`**: Compiles candidate Coglet WASM bundles in isolation and runs deterministic `journal_replay` & compatibility gates, returning signed `64-hex` `CodeTreeHash` `CogletBundle`s + `GateReport`s.

#### Interfaces, Subcomponent → Output Map & `CaosHostProfileFirewall`
| Adapter Sub-Interface | Trigger / Caller | Outputs / Events Produced |
|---|---|---|
| `capabilities()` & `grants()` (+ `kill`) | Startup, grant rotation, or local off-switch | `(revision, Vec<CapabilityEntry>)`, `GrantSnapshot { epoch, entries }`, or latched `Kill { reason }` |
| `subscribe(sink)` (Inbound Event Stream) | External app, device, game, UI, webhook, or SSE | Unsolicited `EventPayload::AdapterEvent` into granted Coglet inboxes |
| `observe(grant_epoch, AdapterRead)` | Staged `Effects.adapter_reads` (`guest-read-1.2`) | `EventPayload::ReadReply { correlation_id, snapshot: u64, result }` |
| `act(grant_epoch, AdapterAction)` | Committed `Effects.adapter_actions` | `ActionAccept { accepted: true }` → async `EventPayload::ActionOutcome` **or** `ActionAccept { accepted: false }` → `EventPayload::ActionRejected` |

```rust
pub struct PacingSnapshot {
    pub headroom: f64,                         // /v1/pacing aggregate pool headroom
    pub build_headroom_ratio: f64,             // /v1/pacing autonomous build share
    pub max_paced_concurrency: u32,            // dynamic gateway concurrency ceiling
    pub interactive_floor: f64,                // 0.20 reserved interactive floor (LaneSteward)
    pub background_shed_threshold: f64,        // 0.30 background discovery shed threshold
    pub capability_pools: BTreeMap<BTreeSet<String>, AvailableSlots>, // lease_broker capability tag sets
}

pub trait Adapter: Send + Sync {
    fn capabilities(&self) -> (u64 /* revision */, Vec<CapabilityEntry>);
    fn grants(&self) -> GrantSnapshot;
    fn subscribe(&self, sink: AdapterInboundSink);
    fn observe(&self, grant_epoch: u64, req: AdapterRead)
        -> BoxFuture<Result<(AdapterValue, u64 /* snapshot */), AdapterError>>;
    fn act(&self, grant_epoch: u64, req: AdapterAction)
        -> BoxFuture<Result<ActionAccept, AdapterError>>;
}
```
- **Inlined `CaosAdapter` & `CaosHostProfileFirewall` (`daveey-caos` Wire Accuracy)**:
  1. **`OpenOrForkSession` & `SealTurn`**: Run over `<= 60s` bounded wire hops (`POST /start/run` → async `/wait/<ticket>` → `40-hex` `CommitSha` on `refs/caos/v4/sessions/<hex(cc/<id>)>/head`).
  2. **`EvalTool` (`POST /mcp`)**: Passes bare `<id>` (stripping `"cc/"` because `caosd` `mcp.rs` prepends `SESSION_PREFIX = "cc/"`), uses non-blocking JSON-RPC `tools/call` `name = "start"` → async `name = "result"` (never blocking `> 60s` on synchronous `name = "run"`), and passes `X-Caos-Max-Result-Chars` so bulky tool outputs spill to session blobs at ingestion time.
  3. **`PublishGitBranch` (`POST /git/push`)**: Sends `{ destination, branch, expected: Option<CommitSha>, commit, force, allow_ignored }` (`#[serde(deny_unknown_fields)]`, with `expected: None` / JSON `null` on create-only branch push and `Some(prior_head_sha)` on `--force-with-lease` updates) + `X-Caos-Git-Token`.
  4. **`CaosHostProfileFirewall`**: Resolves the evaluated tool's root `base` blob OID from CAS and hard-denies `git_blob_oid("host://darwin-arm64/macbook")` (`sha1("blob 27\0host://darwin-arm64/macbook")` = `8d3e1e4a46000f07cde4ed84fb1aabd25cfb75cd`) as well as `macos-macbook` aliases (`ActionRejected(ForbiddenHostProfile)`, closing any `--base:hash=<oid>` bypass). For `caos-tools/macos-iphone-paired` (`host://darwin-arm64/iphone-paired`), requires `{"runtime:caos-daveey", "caos:iphone-paired"}` / `device:iphone-paired` lease grant, NUL-free `cmd`/`cwd`, **verifies** (never re-curries, since `build_curry` forbids rebinding pre-bound parameters) that the tool's pre-bound `worker1` regular-file blob (`100644 | 100755`) equals `CAOS_MACOS_WORKER1_OID_IPHONE_PAIRED` (denying any direct `--base:hash=<oid>` targeting `iphone-paired` without that `worker1`), and curries top-level `arg_tree` regular-file blob `host-auth` (`100644`) alongside caller `cmd` and optional `cwd`, minted per HTTP attempt inside `CaosAdapter` with a fresh single-use CSPRNG **exact `32-hex` lowercase `nonce`** and `deadline = now_epoch_secs + 315`: `cmd1:{deadline}:{nonce}:{hmac_sha256_hex(key, "caos-host-cmd-v1\0host://darwin-arm64/iphone-paired\0{deadline}\0{nonce}\0{cmd_len}:{cmd}\0{cwd_len}:{cwd}")}`.

---

## Level 1 — Execution, Context Compaction & Shared Memory

![Level 1: Worker (+ ContextCompactor), CaosWorker, and MemoryCoglet](./diagrams/level1_execution_and_memory.png)

### 1.1 `Worker<Req, Delivery, Wait, Ckpt, PeerIn, PeerOut>` — Steerable Job Actor with Prefix-Preserving Compaction

#### Function
`Worker<Req, Delivery, Wait, Ckpt, PeerIn, PeerOut>` extends `Actor` for bounded, `< 50ms`-steerable, cancellable multi-turn jobs across any domain, including optional typed sibling peer ports (`PeerIn` / `PeerOut`, e.g., cohort-local `MemoryOut` / `MemoryIn`). Around its non-blocking driver (`step_job`), every `Worker` runs two pure gates — `receive()` at ingress (`0` side effects on reject) and `ship()` at egress (verifying proofs and metered `Usage`). Inside `step_job()`, **`ContextCompactor`** bounds multi-turn context growth across three stages while **preserving append-only byte-identical prompt prefixes** so prefix-cache hit ratios stay high (`3–5×` lower USD burn) and `0` orphaned tool-use/tool-result pairs ever leak:
1. **Stage 1 — Ingestion Spill & Quantized Checkpoint Elision (`< 50ms`, `0` LLM tokens)**: Oversized tool outputs spill into content-addressed session blobs **at tool-return ingestion time** (`max_tool_result_chars`), while any retroactive elision of older medium tool blobs runs only at quantized checkpoint intervals (every `checkpoint_interval_turns >= 12` or alongside Stage 2) — keeping intermediate turns 100% append-only instead of mutating turn `t - N` on every step.
2. **Stage 2 — Threshold Batch Summary**: Fires only at high-water mark (`>= 80%` context window), summarizing a contiguous middle span in one batch so the prefix cache re-anchors cleanly for dozens of subsequent turns.
3. **Stage 3 — Frozen Head, Tail-Appended Protected `Steer` & Pair Guard**: Never mutates the frozen system/spec head; mid-run operator `JobIn::Steer` directives **append at the current turn tail** tagged `PinPolicy::ProtectedFromCompaction` (so they never bust the cached prefix on arrival and are carried verbatim across Stage-2 batch summaries), and paired `(tool_use, tool_result)` envelopes are never split.

#### Interfaces & Subcomponent → Output Map
| Subcomponent | Inputs Consumed | Direct `JobOut` / Internal Artifact Produced |
|---|---|---|
| **`1. receive(&self, req, budget)`** (pure ingress gate) | `JobIn::Submit { job_id, lineage, req, budget }` | **`Accepted { job_id, session_id }`** **or** **`Rejected { job_id, reason }`** (`0` side effects) |
| **`2. ContextCompactor` + `step_job()`** (compacted turn driver) | `ValidJob<Req>`, `Steer` (`< 50ms`), `Cancel`, `Peer(PeerIn)`, `Adapter` / `LLM` replies | Append-only `CompactedTranscript` → **`Progress`**, **`Parked { wait, wip_checkpoint }`**, **`Peer(PeerOut)`**, **or** **`Failed`** |
| **`3. ship(&self, raw, usage)`** (pure egress proof & spend verifier) | `RawDelivery<Delivery>`, accumulated `Usage` (with `cached_tokens_in`) | **`Delivered { job_id, delivery, total_usage }`** **or** **`Failed { job_id, fault, wip_checkpoint, total_usage }`** |

```rust
pub struct CompactionPolicy {
    pub max_tool_result_chars: usize,       // Stage 1a: spill oversized tool outputs to blob:// URIs at ingestion time
    pub checkpoint_interval_turns: u32,     // Stage 1b: >= 12 quantized turns between retroactive blob elisions (append-only between!)
    pub summary_trigger_ratio: f32,         // Stage 2: e.g. 0.80 -> batch middle summary re-anchoring prefix cache
    pub protected_tail_turns: u32,          // Stage 3: preserves ProtectedFromCompaction tail Steers & tool_use/tool_result pairs
}

pub enum JobIn<Req, PeerIn = ()> {
    Submit { job_id: JobId, lineage: LineageCtx, req: Req, budget: Budget },
    Steer  { job_id: JobId, directive: String },    // appended at current turn tail (ProtectedFromCompaction, 0 prefix-cache bust!)
    Cancel { job_id: JobId, reason: CancelReason }, // aborts active turn & releases resources
    Peer   (PeerIn),                                // e.g. MemoryOut from cohort-local MemoryCoglet
}

pub enum JobOut<Delivery, Wait = String, Ckpt = String, PeerOut = ()> {
    Accepted  { job_id: JobId, session_id: SessionId },
    Rejected  { job_id: JobId, reason: RejectReason },
    Progress  { job_id: JobId, usage_delta: Usage },
    Parked    { job_id: JobId, wait: Wait, wip_checkpoint: Option<Ckpt>, usage: Usage },
    Delivered { job_id: JobId, delivery: Delivery, total_usage: Usage },
    Failed    { job_id: JobId, fault: Fault, wip_checkpoint: Option<Ckpt>, total_usage: Usage },
    Peer      (PeerOut),                            // e.g. MemoryIn::Query / Write to cohort-local MemoryCoglet
}

pub trait Worker<Req, Delivery, Wait = String, Ckpt = String, PeerIn = (), PeerOut = ()>:
    Actor<In = JobIn<Req, PeerIn>, Out = JobOut<Delivery, Wait, Ckpt, PeerOut>>
{
    fn receive(&self, req: Req, budget: Budget) -> Result<ValidJob<Req>, RejectReason>;
    fn step_job(
        &mut self,
        events: &[Event<EventPayload<JobIn<Req, PeerIn>>>],
        ctx: &mut StepContext,
    ) -> Result<Effects<JobOut<Delivery, Wait, Ckpt, PeerOut>>, ActorException>;
    fn ship(&self, raw: RawDelivery<Delivery>, usage: Usage)
        -> Result<(Delivery, Usage), Fault>;
}
```

---

### 1.2 `CaosWorker` — Two-Plane CAOS Session Worker

#### Function
`CaosWorker` (`implements Worker<SliceSpec, WorkerDeliverable, CaosWait, CommitSha, MemoryOut, MemoryIn>`) executes repository work across two decoupled planes:
1. **Plane 1 — Prefix-Cached Steerable Turn Loop**: Binds each active `JobId` to an attachable `SessionId` with sticky `llm-gateway` prefix-cache affinity, runs 3-stage `ContextCompactor` across long continuous runs (zero artificial minute/token handoff churn), queries cohort-local `MemoryCoglet` via `JobOut::Peer(MemoryIn::Query)` -> `JobIn::Peer(MemoryOut::Result)` at startup, applies `< 50ms` `Steer` / `Cancel`, and seals `wip_checkpoint: Option<CommitSha>` before parking on a `CaosWait`.
2. **Plane 2 — Content-Addressed CAOS Session Spine**: Evaluates tools in hermetic Nix / `@sha256`-pinned Docker sandboxes on `refs/caos/v4/sessions/<hex(cc/<id>)>/head` (`sources/<repo>/01-<slice_id> -> ST_k`, `40-hex` `CommitSha` / `GitTreeOid`), publishes directly via bare-Git `--force-with-lease` (`POST /git/push`), and **exits immediately** (`0` worker slots held during CI).

- **Idle-Lease `/code` Patching & Offline Secret Grants**: `ManagedCell<CaosWorker>::patch()` swaps `64-hex` `CodeTreeHash` bundles (including `CompactionPolicy`, prompts, skills, or WASM logic) strictly when `active_sessions.is_empty()`, grafting subtrees while keeping mounted `caos-std/*` secret-reading `40-hex` `GitTreeOid` tool trees unchanged (`Tier A`, `0` `secrets-push` calls); privileged secret-tool upgrades (`Tier B`) preflight `tree=<git_tree_oid>` and park on `HumanAskSchema::HumanAuthRequired` (`OfflineSecretPush`) when local signing is required.

---

### 1.3 `MemoryCoglet` — Scoped Working & Institutional Lookup Memory

#### Function
`MemoryCoglet` (`implements Actor<In = MemoryIn, Out = MemoryOut>`) provides shared domain-general tag-and-keyword lookup memory (`MemoryWrite`, `MemoryQuery`, `MemoryResult`) while strictly separating **ephemeral working-run notes** from **versioned external corpus truths** (`CorpusRev`, instantiated with Git `CommitSha` in `AthenaLane`) so `/data` never becomes a split-brain shadow store:
1. **`RecordScope::EphemeralRunNote { ttl_steps }`**: Fast in-flight hypotheses, failure signatures, and coordination notes written by workers and `EconomicsLedger` (idempotent on `(sender.addr, record_id)` from runtime-stamped `Event.sender`, replaceable via `supersedes`, auto-expired by TTL).
2. **`RecordScope::ImportedCorpus { rev: CorpusRev, role_visibility }`**: Read-through indexed mirror of external corpus documents — in `AthenaLane`, `origin/main:.repopt/notes/{project,worker,judge}.md` (enforced via runtime-stamped `Event.sender.role`, **never** a caller-asserted payload field, so `builder`/`replenisher` can never forge `RoleTag::Judge` to exfiltrate `judge.md`) and `.repopt/pop-quiz.jsonl` (parsed with duplicate-key rejection `_unique_object` and **fail-closed filtering to `"held_out_anchor" not in row || row["held_out_anchor"] == false`** so private retention anchors never leak into prompts, returning up to `limit <= 16` top matches per query while keeping Git `.repopt/pop-quiz.jsonl` strictly append-only for `repopt doctor` `ledger_integrity`). Hydrated via `Adapter::observe` on `BootSync { rev }` and `NotifyCorpusUpdated { rev, source_changed: true }`.

```rust
pub struct CorpusRev(pub String); // domain-neutral revision ID (40-hex Git CommitSha in AthenaLane)

pub struct MemoryWrite {
    pub lineage: LineageCtx,
    pub record: RecordId,
    pub text: String,                 // 1..=4096 chars
    pub tags: Vec<Tag>,               // 1..=16 normalized /^[a-z0-9_-]{1,32}$/ tags
    pub supersedes: Option<RecordId>,
    pub scope: RecordScope,
}

/// Role visibility is enforced strictly against runtime-stamped Event.sender.role (unforgeable by guests):
pub struct MemoryQuery {
    pub lineage: LineageCtx,
    pub query_id: QueryId,
    pub text: String,
    pub required_tags: Vec<Tag>,
    pub limit: u8,                    // 1..=16 bounded prompt injection per query
}
```

---

## Level 2 — Routing, Presence & Supervised Multi-Coglet Groups

![Level 2: Router (Presence & CellMail) and Unified CogletGroup](./diagrams/level2_supervision_and_groups.png)

### 2.1 `Router` — Address/Content Routing, `Presence` & Cross-Lane `CellMail`

#### Function
`Router` (`implements Actor<In = RouterIn, Out = RouterOut>`, hosted inside `ManagedCell<Router>` so routing policies are live-patchable from a deterministic rule table up to a `DecideAdapter`-assisted content router) connects Coglets within a composite and across peered hubs/domains:
1. **Authenticated Address Routing (Zero Guest Patch Authority)**: Resolves `cog://<hub>/<domain>/<member>` envelopes locally or across peered hub routers using runtime-stamped `Event.sender` (`AuthenticatedSender`), and delivers `EventPayload::MessageUndelivered` when a target does not exist. Guest `RouterIn` **never** carries `Coglet::patch()` envelopes (manage-port patching belongs strictly to parent supervisor manage ports, preventing arbitrary guest `/code` injection).
2. **Operator observation gate (`Present` vs. `Absent` Check-Ins)**: Tracks whether the human operator is actively watching a coglet/scope (`ObservationMode::Present { observer }`, accepted **only** from `OperatorAdapter` / `RoleTag::Operator`) or letting it run autonomously (`ObservationMode::Absent`). While `Present`, progress thoughts and replies stream live; while `Absent`, routine progress buffers silently into a bounded **`CheckIn`** digest for David's next visit, while **`stuck == true` alarms and 4-schema `AskRequest`s bypass buffering immediately**.
3. **Loop-Safe Cross-Scope `CellMail`**: Routes typed cross-domain/cross-lane handoffs (`CellMail { mail_id, to, root_lineage_id, hop_count, contract_refs, brief }`) directly into a peer scope's intake — **never** editing a sibling repo's working tree directly, **never** opening Git PRs just to deliver mail, and enforcing **`hop_count <= MAX_CELL_MAIL_HOPS (2)` + `root_lineage_id` cycle detection + per-pair rate limits** (escalating `hop_count > 2` to an Offer Brief so two lanes can never ping-pong infinitely).

#### Interfaces & Subcomponent → Output Map
| `Router` Subcomponent | Inputs Consumed | Outputs Produced |
|---|---|---|
| **`1. route_envelope()`** (Authenticated Address / Content Carrier) | `RouterIn::Deliver(RoutedMsg)` + runtime-stamped `Event.sender` | `RouterOut::LocalDeliver`, `RouterOut::PeerForward`, **or** `EventPayload::MessageUndelivered` |
| **`2. observation_gate()`** (`Present` vs. `Absent` Buffer) | `OperatorAdapter` `SetPresence` + `RouterIn::ReportProgress { stuck, summary }` | Live `RouterOut::LiveStream` (when `Present` or `stuck`), buffered `CheckIn` (when `Absent`), `RouterOut::CheckInDigest` on return |
| **`3. cell_mail_bridge()`** (Hop-Capped Cross-Scope Courier) | `RouterIn::SendCellMail(CellMail)` + runtime-stamped `Event.sender` | `RouterOut::DeliverCellMail(VerifiedCellMail)` (`hop_count <= 2`, cycle-checked) **or** `RouterOut::EscalateMailLoop` |

```rust
pub enum ObservationMode {
    Present { observer_session: SessionId, since_ms: u64 },
    Absent  { last_seen_ms: u64 },
}

pub const MAX_CELL_MAIL_HOPS: u8 = 2;

pub struct CellMail {
    pub mail_id: MailId,              // idempotent dedup key across peered routers
    pub to: CogAddr,                  // e.g. "cog://athena/athena/coordinators/pool" (sender stamped from Event.sender!)
    pub root_lineage_id: String,      // detects A -> B -> A cycles immediately
    pub hop_count: u8,                // incremented by Router; > MAX_CELL_MAIL_HOPS escalates to Offer Brief
    pub priority: i32,
    pub contract_refs: Vec<String>,   // upstream contracts/files whose change triggered the handoff
    pub brief: String,                // concrete downstream follow-up task specification
}
```

---

### 2.2 `CogletGroup` — Unified Exception Supervision, Elastic Replicas & Dynamic Topology

#### Function
`CogletGroup` (`implements Coglet<In = GroupIn, Out = GroupOut, Patch = GroupPatchEnvelope>`) **unifies exception supervision, elastic replica pools, and dynamic multi-coglet composition into one Level-2 container** (keeping Level 0 free of raw CBOR topology blobs). Each member entry declares:
- **`ReplicaPolicy`**: `Singleton` (e.g., `"memory"`, `"steward"`, `"economics"`) or `ElasticPool { heartbeat_ms: 30_000, lease_ttl_ms: 300_000, max_exceptions_in_window }` (e.g., `"builder"`, `"verifier"`, `"replenisher"`).
- **`ForkPolicy`**: `CoWForkable` (internal compute & coglet-fs stateful members safely forked into `CanaryCohort`) vs. `SharedCoordinator` (single-writer external-store or merge coordinators never duplicated during canary trials).

`CogletGroup` **catches and handles every child `CellException` and `5m` lease TTL expiry**, emitting `GroupOut::MemberFaulted` / `GroupOut::LeaseExpired` on every fault so `WorkPool` immediately settles leases and frees conflict locks (`0` orphaned `5m` locks), and natively executes **`ReplaceMember`**, **`AddMember`**, and **`RemoveMember`** via `GroupPatchEnvelope::ApplyGroupPlan`.

#### Interfaces & Subcomponent → Output Map
| `CogletGroup` Subcomponent | Inputs Consumed | Outputs Produced |
|---|---|---|
| **`1. member_supervisor()`** (Exception & `5m` Lease Handler) | `GroupIn<MIn>` + child `Err(CellException)` or `30s`/`5m` `HeartbeatTick` | Clean `revision_state.lkg_or_active()` respawn + **`GroupOut::MemberFaulted { member_id, slot_id, directive, exc }`**, **`GroupOut::LeaseExpired`**, **`Alarm::ProbationException`** (whenever **group-level `self.state == Probation` — covering `added_in_probation` members too — or `canary`**), **`Alarm::CircuitTripped`** |
| **`2. prepare_group_plan()`** (Schema, Grant & Acyclic Validator) | `GroupPatchPlan { generation, mutations, updated_routes }` | `Ok(PreparedTopology)` **or** `Err(TopologyAlarm::{DanglingRoute, PortSchemaMismatch, SelfLoopReroute, DuplicateMember, BasisMismatch, GrantCeilingExceeded})` (`0` members mutated) |
| **`3. apply_reversible_topology()`** (`Replace` / `Add` / `Remove`) | Validated `GroupPatchEnvelope` at idle-lease boundary | `RevisionState::Probation` (retains `lkg_rev = R0`, tracks `added_in_probation`, holds detached members in `standby_removed`; `RollbackGroupToLkg` emits `MemberFaulted` to free active locks before tearing down `added_in_probation` and triggers `BootSync` on re-attached `standby_removed` members) |

```rust
pub enum GroupIn<MIn> {
    Targeted      { member_id: MemberId, slot_id: Option<SlotId>, msg: MIn },
    Broadcast     (MIn),
    HeartbeatTick { now_ms: u64 },
}

pub enum ReplicaPolicy {
    Singleton,
    ElasticPool { heartbeat_ms: u64, lease_ttl_ms: u64, max_exceptions_in_window: (u32, u64) },
}

pub enum ForkPolicy {
    CoWForkable,       // e.g. memory, builder, verifier, replenisher
    SharedCoordinator, // e.g. steward, economics, evaluator, pool, shipyard
}

pub enum MemberMutation {
    ReplaceMember {
        member_id: MemberId,
        expected_rev: CodeTreeHash,
        new_bundle: CogletBundle,             // signed 64-hex CodeTreeHash + Manifest + PortSchema
    },
    AddMember {
        member_id: MemberId,
        bundle: CogletBundle,
        replicas: ReplicaPolicy,
        fork_policy: ForkPolicy,
        wiring: MemberWiring,
    },
    RemoveMember {
        member_id: MemberId,
        expected_rev: CodeTreeHash,
        drain: DrainPolicy,                   // QuiesceActiveLeases | ImmediateCancel
        reroute_inbound_to: Option<MemberId>, // checked: target != caller && out_schema == target.in_schema
    },
}

pub enum GroupPatchEnvelope {
    MemberPatch          { member_id: MemberId, patch: LeafPatchEnvelope },
    ApplyGroupPlan       (GroupPatchPlan),
    ConfirmGroupProbation { expected_generation: u64 },
    RollbackGroupToLkg   { expected_generation: u64, reason: String },
}

pub enum GroupOut<MOut> {
    Domain        { member_id: MemberId, slot_id: Option<SlotId>, out: MOut },
    MemberFaulted { member_id: MemberId, slot_id: Option<SlotId>, directive: ExceptionDirective, exc: CellException },
    LeaseExpired  { member_id: MemberId, slot_id: SlotId, lease_epoch: u64 },
}
```

---

## Level 3 — Economics, Blind Valuation & Closed-Loop Attribution

![Level 3: Unified EconomicsLedger and Independent Blind ValueEvaluator](./diagrams/level3_cost_value_feedback.png)

### 3.1 `EconomicsLedger` — Synchronous Cost Prediction, Proven Actuals, Lineage & Lesson Distillation

#### Function
`EconomicsLedger` (`implements Actor<In = EconIn, Out = EconOut>`) **unifies cost forecasting, causal lineage attribution, provenance-checked actuals calibration, and feedback routing into one domain-general Level-3 engine** — eliminating async `WaitingForQuote` state machines across callers while preserving 100% deterministic single-cell WASM `journal_replay`:
1. **Replay-Deterministic `0`-Hop `CostSnapshot` Quotes (Zero Shared Memory)**: Maintains stratified `(subsystems, work_class, slice_bucket, cache_tier)` quantile windows and emits a self-contained value **`EconOut::SnapshotPublished(CostSnapshot)`** on boot and after each `ProvenComplete` actual-spend calibration. Consumers (`WorkPool` and `LaneSteward`) persist `latest_cost_snapshot: CostSnapshot` in their private `/data` (seeded at `snapshot_epoch = 0` with `ColdStartPrior`) and call `self.latest_cost_snapshot.quote(&CostSubject) -> CostForecast` locally in **`0` quote-time hops** — respecting WASM linear-memory isolation and deterministic single-cell journal replay.
2. **Two-Horizon Causal Lineage & `ProvenComplete` Calibration (`unknown != $0.00`)**: Joins operator ratings/overrides/steers, verification bounces, gateway spend receipts, `CohortDelivered`, `OutcomeReverted`, and `RealizedValue` to exact `(cohort_id, variant_tag, member_revisions)` lineage. `ProvenComplete` `ActualSpend` calibrates `CostSnapshot` immediately at delivery (actuals lacking `SpendProvenance::ProvenComplete` record `cost_known = false` and never pollute `p50`/`p90` quantiles as `$0.00`), while `OptimizerCredit(CohortCreditRecord { credit_seq, supersedes_seq, .. })` settles after `ValueEvaluator`'s `RealizedValue`.
3. **4-Loop Closed Fan-Out & Append-Only Guardrail Distillation**: Dispatches `< 1s` `TacticalSteer`, forwards `EvaluateCohort(CompletedCohort)` (with `proven_group_tokens`) + `OutcomeAdjustment`s to `ValueEvaluator`, emits monotonic `CohortCreditRecord` (`group_value_per_mtok`) to `SelfOptimizing`, and distills recurring misses into `MemoryWrite` working notes + `GraduateToGuardrail` proposals (which **append-only** to `.repopt/pop-quiz.jsonl`, rotating aged rows exclusively into sequential `<= 500`-record 3-digit shards `.repopt/archive/pop-quiz-{NNN}.jsonl` + `.repopt/archive/index.json` via `prune_pop_quiz(..., write=True, archive=True)` to preserve `repopt doctor` `ledger_integrity`).

#### Interfaces & Subcomponent → Output Map
| `EconomicsLedger` Subcomponent | Inputs Consumed | Outputs Produced |
|---|---|---|
| **`1. cost_snapshot_forecaster()`** (Journaled Snapshot + Calibrator) | `ProvenComplete` `ActualSpend` (`MeteredSpend` + `CohortDelivered`) | **`EconOut::SnapshotPublished(CostSnapshot)`** (persisted in caller `/data` for `0`-hop `CostSnapshot::quote()`), `CalibrationDelta`, **`Alarm::CostUnderestimationDrift`** (`> 20%` `p90` breach) |
| **`2. lineage_and_credit_router()`** (Dedup & 2-Horizon Join) | `Operator`, `Verification`, `MeteredSpend`, `CohortDelivered`, `OutcomeReverted`, `RealizedValue` | **`EconOut::TacticalSteer`** (`< 1s`), **`EconOut::EvaluateCohort(CompletedCohort)`**, **`EconOut::ToValueEvaluator(OutcomeAdjustment)`**, **`EconOut::OptimizerCredit(CohortCreditRecord)`** |
| **`3. lesson_distiller()`** (Working Memory & Append-Only Guardrails) | Recurring bounce, revert & operator-correction signatures | **`EconOut::MemoryLesson(MemoryWrite)`** → `MemoryCoglet` + **`EconOut::GraduateToGuardrail(GuardrailProposal)`** (append-only ledger) |

```rust
pub struct CostSnapshot {
    pub snapshot_epoch: u64,
    pub strata: BTreeMap<CostStratumKey, StratumQuantiles>, // self-contained empirical p50/p90 tables (n >= 3)
    pub priors: BTreeMap<WorkClass, ColdStartPrior>,        // explicit fallback priors when n < 3
    pub rolling_24h_ceremony_share: f64,
    pub auto_approve_max_p90_usd: f64,
    pub runaway_cost_cap_usd: f64,
    pub ceremony_max_24h_share: f64,
}
impl CostSnapshot {
    pub fn quote(&self, subject: &CostSubject) -> CostForecast; // 0-hop pure deterministic lookup over private /data!
}

pub struct CostForecast {
    pub forecast_id: ForecastId,
    pub subject_id: SubjectId,
    pub tokens_p50: u64,
    pub tokens_p90: u64,
    pub expected_cache_hit_ratio: f32,        // models 3-5x prefix-cache USD leverage explicitly
    pub cost_usd_p50: f64,
    pub cost_usd_p90: f64,
    pub active_minutes_p50: f64,
    pub active_minutes_p90: f64,
    pub predicted_value_per_mtok: Option<f64>,
    pub basis: ForecastBasis,                 // EmpiricalQuantile { sample_size } | ColdStartPrior { prior_id }
    pub verdict: BudgetVerdict,               // AutoApproveEligible | EscalateOfferBrief | DeferCeremonyCap | RejectRunawayCap
}

pub struct CohortCreditRecord {
    pub cohort_id: CohortId,
    pub credit_seq: u32,                                    // monotonic per cohort; supersedes_seq replaces on HumanScoreOverride
    pub supersedes_seq: Option<u32>,
    pub variant_tag: CohortTag,                             // Lkg(G) | Canary(G + 1)
    pub member_revisions: BTreeMap<CogletId, CodeTreeHash>, // participating memory + worker revisions
    pub member_tokens: BTreeMap<CogletId, u64>,
    pub total_group_tokens: u64,                            // fixed denominator: original cohort group tokens
    pub realized_net_value: f64,
    pub group_value_per_mtok: Option<f64>,                  // realized_net_value / original_group_mtok (iff ProvenComplete)
}
```

---

### 3.2 `ValueEvaluator` — Independent Blind Result Valuation, Probes, Parsimony & `+24h` Soak

#### Function
`ValueEvaluator` (`implements Actor<In = ValueIn, Out = ValueOut>`) is kept strictly separate from workers, `CommitPipeline`, and `EconomicsLedger` because it owns **asynchronous domain-general blind judgment and a monotonic `+24h` soak state machine**:
1. **Immediate Whole-Cohort Blind Valuation (`ValueAssessment`)**: Combines objective **`ProbeDelta`s**, a **pinned reference model's blind evaluation** (`CompletedCohort` with worker self-summary withheld!), and structural **`ParsimonyMetrics`** (`-complexity_tax` on added units/LOC/files/routes/deps + `+deletion_bonus` when `net_unit_delta < 0` with green probes), recording durable `CohortSoakState::Soaking { timer_id }` and staging a one-shot **`+24h` `TimerRequest`**.
2. **Idempotent Monotonic Delayed Settlement (`Soaking -> Reverted | Settled`)**:
   - If `+24h` `EventPayload::Timer` fires while `Soaking`, transitions to `Settled` and emits `ValueOut::Realized(RealizedValue)`.
   - If `PostDeliveryRevert { cohort_id, revert_rev: ArtifactRev, recovery_usage }` arrives early (e.g., at `+2h`), transitions `Soaking -> Reverted` immediately (so the non-cancellable `+24h` `Timer` wake is a **pure no-op** and never overwrites the clawback!) and computes **`realized_net_value = -revert_base_penalty - (recovery_cost_weight * recovery_mtok)`** divided by the **fixed `original_proven_group_mtok` denominator** (so larger recovery token burn strictly worsens `realized_value_per_mtok`, and manual human reverts with `recovery_usage == None` still score cleanly).
   - `HumanScoreOverride` at any stage emits an updated `RealizedValue { credit_seq: prev + 1, supersedes_seq: Some(prev), .. }`, while `> 25%` 7d `val/Mtok` drops vs. 30d baseline raise `Alarm::ValuePerMtokRegression`.

---

## Level 4 — Unified Scheduling, Trunk Convergence & Self-Optimization

![Level 4: Unified WorkPool, CommitPipeline, and SelfOptimizing](./diagrams/level4_pools_landing_optimization.png)

### 4.1 `WorkPool` — Unified 4-Tier Agenda Intake, `stale_premise` Guard, Dual Pacing & DAG Scheduler

#### Function
`WorkPool` (`implements Actor<In = PoolIn, Out = PoolOut>`, hosted as `ManagedCell<WorkPool>`) **unifies 4-tier priority agenda intake and parallel DAG scheduling in one single-writer coordinator** over ACID state in `WorkEngineStore` — eliminating watermark-mirroring chatter between separate actors:
1. **`1. agenda_and_premise_intake()`** (4-Tier Priority Waterfall + Synchronous `CostSnapshot` Gate + `stale_premise` Quarantine):
   - Evaluates the 4-tier priority waterfall directly over `WorkEngineStore` counters (`0` polling crons): **(1) `P0` Self-Heal (`100`)** on broken `main` / critical alerts > **(2) Operator, `GuardrailProposal` & Cross-Lane `CellMail` Specs (`85`)** > **(3) Every-15-Commit Subtractive `Simplify` (`70`, `net_non_test_loc_delta < 0`)** > **(4) ROI-Ranked `.repopt/` `Replenish` (`50`)** when `ready_product < 3` outside the `15m` empty-repo cooldown.
   - Quotes every candidate synchronously from its journal-replicated `/data` **`self.latest_cost_snapshot.quote(&subject)`** (`0` quote-time hops, `0` async quote wait states): `AutoApproveEligible` enters DAG splitting immediately; `EscalateOfferBrief` emits `PoolOut::EscalateAsk(AskRequest)`, unparking on `PoolIn::AskResolved { ask_id, decision }` (`ApproveBuild | ApproveBacklog | Approve | Reject | Defer7d | Riff`).
   - **Blob-Accurate, DAG-Aware `stale_premise` Quarantine & Active Preemption**: On `PoolIn::MainMerged { new_head, landed_cohort_id, landed_slice_id, changed_blobs, superseded_specs }`, downstream DAG descendants of `landed_slice_id` are **exempt** from self-inflicted path-overlap quarantine (advancing their base to `new_head`); unrelated queued, `Parked`, **and active** slices quarantine (`QuarantineReason::StalePremise`, preempting active workers in `< 50ms` via `PoolOut::SendWorkerCmd(JobIn::Cancel(StalePremise))`) whenever `superseded_specs` matches or `changed_blobs[path] != Some(expected_blob_oid)`.
2. **`2. dual_paced_lock_dispatcher()`** (Hardware Capability + LLM Token Pacing + `100k/15%` Guard + `ConflictKeyLockTable`):
   - Dispatches ready DAG slices (`in_degree == 0`) whenever `PacerAdapter`'s `PacingSnapshot` reports **both** `/v1/pacing` LLM headroom **and** matching `lease_broker` `capability_pools` (`{"linux"}`, `{"runtime:caos-daveey", "caos:linux"}`, `{"runtime:caos-daveey", "caos:macos"}`, `{"runtime:caos-daveey", "caos:iphone-paired"}`), enforcing priority aging, the `100k / 15%` ceremony guard (**5 deadlock-free exemptions**: `P0`/Operator `Product`, 15-commit `Simplify`, **`vetter` ask-vetting & `lane_guardian`**, `<= 1` blocking `QuarantineReplan`, and `1`-slot starved-lane `Replenish`), and sorted lease-scoped `conflict_keys` locks (deferring colliding keys only when `LandingStatus.actively_merging == true`).
3. **`3. lease_fault_and_sink_settler()`**:
   - Processes `PoolIn::{ExecutionEvent(OptOut<GroupOut<ExecMemberOut>, WorkSpec>), AskResolved, CancelWork, UpdateLaneDials, CostSnapshotUpdated}`, immediately calls `WorkEngineStore::settle_lease` on `GroupOut::{MemberFaulted, LeaseExpired}` (`0` orphaned `5m` locks), streams `LandingRequest { path_fences, lease_settled_epoch, .. }` to `CommitPipeline`, schedules `ExistingPrBounce` repairs, and emits `PoolOut::CohortLanded` + `PoolOut::EmitFeedback` to `EconomicsLedger`.

---

### 4.2 `CommitPipeline` — Event-Driven Per-PR Validator, `ExactHead` / `GithubMergeQueue` Landings & Revert Detector

#### Function
`CommitPipeline` (`Shipyard`, `implements Actor<In = CommitIn, Out = CommitOut>`) lands completed slice PRs onto `main` over schema-isolated `ShipyardStore` (`repo_configs`, `merge_queue_items`, `webhook_deliveries`, plus Phase-1 `landed_cohorts` DDL for 24h revert matching; `0` polling crons, `0` cross-schema SQL joins):
- **Stage 1**: Verifies `lease_settled_epoch`, `path_fences`, and `simplify` `net_non_test_loc_delta < 0`.
- **Stage 2**: Supports both `repo_configs.merge_strategy` modes on `athena:origin/main`: **`MergeStrategy::ExactHeadSquash`** (`main_healthy` hold with `actively_merging = false`, `1×` `patch_identical` `git range-diff` rebase carry-over, single-merger squash-merge) and **`MergeStrategy::GithubMergeQueue`** (enqueues onto native GitHub `merge_group` — **never** force-rebasing or passing `--delete-branch` on merge-queue repos such as `coglet` or `babybear`).
- **Stage 3**: Emits `CommitOut::MainMerged { new_head, landed_cohort_id, landed_slice_id, changed_blobs, superseded_specs, touched_repopt }` (driving **both** blob-accurate `WorkPool` `stale_premise` checks and `MemoryCoglet` `NotifyCorpusUpdated`) and `CommitOut::RevertDetected { cohort_id, revert_sha }` (to `EconomicsLedger`).

---

### 4.3 `SelfOptimizing<G, Grad = ()>` — Exception-Safe Multi-Coglet Group Optimizer

#### Function
`SelfOptimizing<G: Coglet, Grad = ()>` (`implements Coglet<In = OptIn<G::In>, Out = OptOut<G::Out, Grad>, Patch = SelfOptPatch<G::Patch>>`, instantiated in `AthenaLane` as `SelfOptimizing<CogletGroup, WorkSpec>`) wraps `execution_group: CogletGroup` together with a supervised `OptimizationController`:
1. **Exception- & Alarm-Safe Step Isolation**: Steps `target` (`Lkg`), `canary_cohort` (`Canary`), and `controller` (`CohortCreditRecord`, `CalibrationDelta`, `FactoryAdapter` replies). Triggers coupled `RollbackGroupToLkg` on **both** direct `Err(CellException)` in `Probation` **and** `Ok(fx)` carrying `AlarmKind::ProbationException` (raised on any group-probation fault, including `added_in_probation` members!), draining active probation slots via `MemberFaulted` and committing the rollback atomically.
2. **Two-Speed Optimization + Selective `CoWForkable` `CanaryCohort`**: Fast working-memory lessons route directly inside `SelfOptimizing::step()` into `target`'s `"memory"` member (`0` dangling external wires); outbound events preserve cohort provenance via **`OptOut::Domain { variant_tag: CohortTag, out: G::Out }`** (so `WorkPool` never confuses overlapping `Lkg(G)` vs. `Canary(G+1)` `(member_id, slot_id)` leases or `MemberFaulted` events); structural `/code` and topology changes build & replay via `FactoryAdapter`, fork **only `CoWForkable` members** (`memory` with an `O(1)` CoW `/data` snapshot + `builder`/`verifier`/`replenisher` + `AddMember`/`RemoveMember`, verifying prefix-cache hit preservation), score joint `group_value_per_mtok`, discard CoW trial scratch at quiescent cutover, enforce Expand-Then-Contract Probation, and emit `OptOut::Graduate(Grad)` (`WorkSpec` PRs appending to `.repopt/` in `AthenaLane`).

---

## Level 5 — Autonomous Repository Lane Assembly

![Level 5: Complete Consolidated AthenaLane Architecture](./diagrams/level5_athena_lane.png)

### 5.1 `LaneSteward` & `OperatorAdapter` — `Presence`-Aware Intake, Synchronous Cost Briefs & 4-Schema Ask Gate

#### Function
`LaneSteward` (`implements Actor<In = StewardIn, Out = StewardOut>`) hosts the persistent compacted `session_kind = "lane"` dialogue (`interactive_floor: 0.20`, exempt from the `15%` ceremony cap), caches `StewardIn::CostSnapshotUpdated(CostSnapshot)` in private `/data` to annotate Offer Briefs synchronously via **`self.latest_cost_snapshot.quote()`** (`0` quote-time hops, `100%` journal-replay deterministic), routes live replies through **`Router`'s `Presence` gate** (live stream when `Present`, `CheckIn` digest when `Absent`, immediate push for 4-schema `AskRequest`s), forwards `< 50ms` `Steer`/`Cancel` and `AskDecision`s to `WorkPool`, and streams `OperatorFeedback` into `EconomicsLedger`.

```rust
/// Strict extra="forbid" 4-Schema Outbound Ask Firewall + atomic lease-fenced parking_pair invariants:
/// - park_card_id.is_some() == release_run_id.is_some()
/// - release_run_id.is_some() => lease_epoch.is_some() (>= 1)
/// - wip_branch.is_some() => release_run_id.is_some()
/// - Required Phase-1 Expand-Then-Contract work-engine server migration BEFORE callers emit new fields:
///   (1) widen app.py:541 wip_branch check to accept ^caos/[0-9a-f]{40}$ alongside wip/{park_card_id}/...
///   (2) add optional cost_p90_usd & forecast_basis to models.Proposal(Strict)
///   (3) add 'offline_secret_push' + optional local_command_hint to models.Auth(Strict)
pub struct AskRequest {
    pub title: String,
    pub card_id: Option<SliceId>,
    pub lane: Option<LaneId>,
    pub dedup_key: Option<String>,
    pub park_card_id: Option<SliceId>,
    pub release_run_id: Option<RunId>,
    pub lease_epoch: Option<u64>,
    pub wip_branch: Option<String>,
    pub kind: AskKind, // "proposal_offer" | "external_side_effect" | "spend_or_prod_risk" | "human_auth_required"
    pub payload_json: HumanAskSchema,
}

pub enum HumanAskSchema {
    ProposalOffer {
        pros: Vec<String>,              // non-empty
        cons: Vec<String>,              // non-empty
        cost_of_being_wrong: String,
        recommendation: String,
        estimated_cost_usd: f64,        // >= 0.0 (from local /data CostSnapshot::quote().cost_usd_p50)
        slices: u32,                    // >= 1
        #[serde(skip_serializing_if = "Option::is_none")]
        cost_p90_usd: Option<f64>,      // Phase-1 Expand-Then-Contract optional CostForecast tail field
        #[serde(skip_serializing_if = "Option::is_none")]
        forecast_basis: Option<String>, // Phase-1 Expand-Then-Contract optional basis ("empirical" | "prior")
    },
    ExternalSideEffect {
        target_system: String,
        recipient_or_url: String,
        exact_outbound_body: String,
        reason: String,
    },
    SpendOrProdRisk {
        risk_tier: RedRiskLiteral,      // strictly "red"
        impact_summary: String,
        rollback_plan: String,
        estimated_spend_usd: f64,       // >= 0.0
    },
    /// Auth::physical_recovery XOR invariant (athena:origin/main:services/work-engine/src/work_engine/models.py:72-84):
    /// - If physical_gate is Some: takeover_stream_url, oauth_url, user_code, and broker_request_id MUST all be None
    ///   (local_command_hint is a Phase-1 Expand-Then-Contract field permitted ONLY when physical_gate == Some(OfflineSecretPush)).
    /// - If physical_gate is None: takeover_stream_url MUST be non-empty (and local_command_hint == None).
    HumanAuthRequired {
        service: String,
        session_id: SessionId,
        takeover_stream_url: Option<String>,
        physical_gate: Option<PhysicalGate>, // HardwarePasskey | TouchId | Sms | Captcha | OfflineSecretPush (Phase-1)
        #[serde(skip_serializing_if = "Option::is_none")]
        local_command_hint: Option<String>,  // Phase-1 Expand-Then-Contract addition on models.Auth(Strict)
        broker_request_id: Option<String>,
        oauth_url: Option<String>,
        user_code: Option<String>,
    },
}
```

---

### 5.2 `AthenaLane` — Complete Consolidated Repository System (`15` Building Blocks)

#### Unified Topology & Subcomponent → Output Map
`AthenaLane` (`implements Coglet<In = LaneEvent, Out = LaneOutput, Patch = LanePatchEnvelope>` at `cog://athena/<repo>`) is a direct composite `Coglet` (so `LanePatchEnvelope` preserves full typed manage-port routing across `router`, `coordinators`, and `execution_group` rather than collapsing to a leaf `ManagedCell`'s `LeafPatchEnvelope`):

| `AthenaLane` Unit | Policy | Inputs Consumed | Outputs Produced |
|---|---|---|---|
| **`Router`** (`"router"`) | `ManagedCell<Router>` | Authenticated envelopes (`Event.sender`), `OperatorAdapter` `Presence`, `CellMail` | Addressed deliveries, `CheckIn` digests vs. live streams, hop-capped `CellMail` (`0` mail PRs) |
| **`LaneSteward`** (`"coordinators/steward"`) | `SharedCoordinator` | `OperatorAdapter` chat + journaled `CostSnapshotUpdated` | `StewardReply`, `0`-hop cost-quoted `WorkSpec` → `WorkPool`, `OperatorFeedback` → `EconomicsLedger` |
| **`EconomicsLedger`** (`"coordinators/economics"`) | `SharedCoordinator` | Feedback, `MeteredSpend`, `CohortDelivered`, `OutcomeReverted`, `RealizedValue` | `SnapshotPublished(CostSnapshot)` → `/data`, `< 1s` `TacticalSteer`, `CompletedCohort` → `ValueEvaluator`, `CohortCreditRecord`, `MemoryWrite` + append-only `GuardrailProposal` |
| **`ValueEvaluator`** (`"coordinators/evaluator"`) | `SharedCoordinator` | `CompletedCohort` + `+24h` `Timer` / `OutcomeAdjustment` | Blind `ValueAssessment` + `+24h` `TimerRequest` (`Soaking -> Reverted \| Settled`), `RealizedValue`, `Alarm::ValuePerMtokRegression` |
| **`WorkPool`** (`"coordinators/pool"`) | `SharedCoordinator` | Alerts, tasks, `CellMail`, `GuardrailProposal`, `MainMerged`, `PacingSnapshot`, `AskResolved`, `CancelWork`, `UpdateLaneDials`, `CostSnapshotUpdated`, `LandingStatus` | 4-tier agenda + blob-accurate `stale_premise` quarantine/preemption, dual hardware+token `DispatchSlice` (`Lkg` \| `Canary`), `LandingRequest`, `CohortLanded` |
| **`execution_group: SelfOptimizing<CogletGroup, WorkSpec>`** (`"memory"`, `"builder"`, `"verifier"`, `"replenisher"`) | **`CoWForkable`** | `OptIn::{Domain, Broadcast(NotifyCorpusUpdated), Credit, Calibration}` + `FactoryAdapter` bundles | Cohort-local `Peer(MemoryIn/Out)`, compacted `JobOut`, `MemberFaulted` (immediate lock release), internal `FastMemoryPatch`, `.repopt/` `OptOut::Graduate(WorkSpec)` |
| **`CommitPipeline`** (`"coordinators/shipyard"`) | `SharedCoordinator` | `LandingRequest` (`+ path_fences`) + `GitAdapter` webhooks | `ExactHeadSquash` or `GithubMergeQueue` `LandingStatus`, `MainMerged` (`changed_blobs` + `.repopt/` sync), `RevertDetected` |

```rust
pub enum LanePatchEnvelope {
    Router         (LeafPatchEnvelope),
    Coordinators   (GroupPatchEnvelope),
    ExecutionGroup (SelfOptPatch<GroupPatchEnvelope>),
}

pub struct AthenaLane {
    pub manifest: Manifest,
    pub router: ManagedCell<Router>,                                    // Presence CheckIn + authenticated routing + hop-capped CellMail
    pub coordinators: CogletGroup<CoordinatorIn, CoordinatorOut>,       // 5 SharedCoordinators: "steward", "economics", "evaluator", "pool", "shipyard"
    pub execution_group: SelfOptimizing<CogletGroup<ExecMemberIn, ExecMemberOut>, WorkSpec>, // 4 CoWForkable members: "memory", "builder", "verifier", "replenisher"
}

impl Coglet for AthenaLane {
    type In = LaneEvent;
    type Out = LaneOutput;
    type Patch = LanePatchEnvelope;
    /* manifest + step + typed manage-port patch */
}
```

#### `WorkEngineStore` (7 Atomic Single-Transaction Commands via `StorageAdapter`)
1. `claim_ready_slice(lane, pacing: PacingSnapshot)` — `FOR UPDATE SKIP LOCKED` claim matching **both** `/v1/pacing` LLM headroom and `lease_broker` `capability_pools`, priority+age, `100k / 15%` ceremony guard (including `vetter` & `lane_guardian` exemptions), and sorted `conflict_keys` lease locks.
2. `settle_lease(run_id, outcome, wip_checkpoint, usage)` — immediately releases `conflict_keys` locks (on normal exit, `CaosWait` park, or `CogletGroup::{MemberFaulted, LeaseExpired}`), records provenance-tagged tokens + cache hits, and writes `LandingRequest` outbox.
3. `close_slice_or_quarantine_stale(slice_id, terminal_state)` — closes slice or quarantines blob-mismatched `StalePremise` specs/slices on `MainMerged` (exempting downstream DAG descendants of `landed_slice_id`), auto-clears open asks, updates `commits_since_simplify`, unlocks ready `depends_on` slices, and triggers `CohortLanded` on DAG sink merge.
4. `create_ask_and_park(ask: AskRequest)` — enforces strict 4-schema `HumanGate` firewall + `Auth::physical_recovery` XOR invariant + lease-fenced `parking_pair` (`wip_branch = "caos/<40-hex>"` after Phase-1 expansion).
5. `resolve_ask_and_unpark(ask_id: AskId, decision: AskDecision)` — atomically applies `ApproveBuild | ApproveBacklog | Approve | Reject | Defer7d | Riff` (+ optional `grant_ttl`), unparking `TypedWait::HumanAsk` slices or admitting Offer-Brief `WorkSpec`s.
6. `apply_landing_status(status: LandingStatus)` — idempotently settles `Merged`, `Rejected` (`ExistingPrBounce`), or `Waiting { actively_merging }`.
7. `apply_dag_patch(patch: DagPatch)` — inserts `added_slices` + edges, rewires active downstream `depends_on_ids` from `replaced_slice` to `added_slices`' sinks (cycle-checked), archives `replaced_slice`, and promotes ready slices.
