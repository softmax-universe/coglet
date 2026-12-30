//! Engine-agnostic Level 0–4 typed `Actor` and `Coglet` composition calculus.
//!
//! `coglet-actors` is a pure-Rust leaf workspace crate (zero internal `coglet-*` dependencies
//! and zero C/WAMR bindings) providing:
//! - **Level 0 (`actor`, `cell`, `adapter`)**: `Actor`, `ManagedCell<A>`, `Coglet`, `Manifest`,
//!   `StepBudgets`, validated 64-hex `CodeTreeHash`, `LeafPatchEnvelope`, `RevisionState`, and `Adapter`.
//! - **Level 1 (`worker`, `memory`)**: Steerable `Worker` + 3-stage prefix-preserving `ContextCompactor`
//!   and runtime-stamped role-enforced `MemoryCoglet`.
//! - **Level 2 (`router`, `group`)**: `Presence`-aware `Router` (hop-capped `CellMail`, zero guest patch
//!   authority) and `CogletGroup<MIn, MOut>` (exception & `5m` lease supervision, heterogeneous `MemberCell`,
//!   and reversible `GroupPatchEnvelope`).
//! - **Level 3 (`economics`, `evaluator`)**: `EconomicsLedger` (`0`-hop `CostSnapshot::quote()`,
//!   `ProvenComplete` calibration gate, two-horizon lineage credit, append-only pop-quiz rotation)
//!   and blind `+24h` soak `ValueEvaluator`.
//! - **Level 4 (`optimizing`)**: `SelfOptimizing<G, Grad>` (`CoWForkable`-only `CanaryCohort` trials
//!   and coupled `RollbackGroupToLkg` on probation faults or alarms).

pub mod actor;
pub mod adapter;
pub mod cell;
mod cost_snapshot;
pub mod economics;
pub mod evaluator;
pub mod group;
mod group_plan;
pub mod memory;
pub mod optimizing;
pub mod router;
pub mod worker;

pub use actor::{
    Actor, ActorException, Alarm, AlarmKind, AlarmSeverity, AuthenticatedSender, CodeTreeHash,
    CodeTreeHashError, CogAddr, Effects, Event, EventPayload, ExceptionKind, LineageCtx, RoleTag,
    SpendProvenance, StepContext, Telemetry, Usage,
};
pub use adapter::{
    ActionAccept, Adapter, AdapterAction, AdapterError, AdapterInboundSink, AdapterRead,
    AdapterValue, CapabilityEntry, GrantSnapshot, PacingSnapshot,
};
pub use cell::{
    CellException, Coglet, LeafPatchAction, LeafPatchEnvelope, ManagedCell, Manifest,
    RevisionState, StepBudgets,
};
pub use economics::{
    BudgetVerdict, CalibrationDelta, CohortCreditRecord, CohortTag, ColdStartPrior, CostForecast,
    CostSnapshot, CostStratumKey, CostSubject, EconIn, EconOut, EconomicsLedger, ForecastBasis,
    GuardrailProposal, StratumQuantiles, WorkClass, plan_pop_quiz_archive_rotation,
};
pub use evaluator::{
    BlindCohortInput, CohortSoakState, CompletedCohort, EvaluatorConfig, OutcomeAdjustment,
    ParsimonyMetrics, ProbeDelta, RealizedValue, SOAK_DURATION_MS, ValueAssessment, ValueEvaluator,
    ValueIn, ValueOut,
};
pub use group::{
    AdaptedMember, CogletBundle, CogletGroup, DrainPolicy, ExceptionDirective, ForkPolicy, GroupIn,
    GroupOut, GroupPatchEnvelope, GroupPatchPlan, MemberCell, MemberMutation, MemberWiring,
    PortSchema, PreparedTopology, ReplicaPolicy, TopologyAlarm, prepare_group_plan,
};
pub use memory::{
    CorpusRev, MemoryCoglet, MemoryError, MemoryHit, MemoryIn, MemoryOut, MemoryQuery, MemoryWrite,
    RecordScope, import_pop_quiz_jsonl, parse_json_rejecting_duplicate_keys,
};
pub use optimizing::{FactoryGateReport, OptIn, OptOut, SelfOptPatch, SelfOptimizing};
pub use router::{
    CellMail, CheckInItem, DeliveredMsg, MAX_CELL_MAIL_HOPS, ObservationMode, PresenceMode, RoutedMsg, Router,
    RouterIn, RouterOut, VerifiedCellMail,
};
pub use worker::{
    Budget, CancelReason, CompactionPolicy, ContextCompactor, Fault, JobIn, JobOut, PinPolicy,
    RawDelivery, RejectReason, TranscriptEntry, TranscriptTurn, ValidJob, Worker, WorkerDriver,
};
