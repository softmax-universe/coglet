//! `coglet-skills` — Active Self-Managing Skills Coglet (Phase 1a core).
//!
//! A `wasm32-wasip1`-clean leaf SDK: skills are canonical compact JSON files in a path-addressed tree
//! behind a [`store::SkillStore`] primitive (no SQLite, OS, network or clock). Depends only on
//! `serde`, `serde_json`, `coglet-actors` and `coglet-memory`.

pub mod coglet;
mod docs;
pub mod engine;
pub mod model;
pub mod store;

pub use coglet::{
    ConsolidationReason, SkillsCoglet, SkillsConfig, SkillsIn, SkillsOut, StepMeta, TreeChange,
};
pub use engine::{
    CatalogEntry, EngineError, Meta, Outcome, OutcomeResult, QueryTelemetryDelta, ReadReply,
    ResolvedDeps, SearchHit, SearchRequest, SkillsEngine, Summary, Telemetry,
};
pub use model::{
    HealthStatus, ModelError, ScopeProfile, SkillKind, SkillOrigin, SkillPath, SkillRecord,
    SkillStats, SkillStatus,
};
pub use store::{
    MemStore, OverlayStore, ReadOnlySkillStore, SkillStore, StepContextStore, StoreError,
    TOMBSTONE_BYTES,
};
