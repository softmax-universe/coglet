//! Coglet surface SDK core for spec-v0 (surface protocol 0.1 and 0.2).
//!
//! See `README.md` for scope, guarantees and the list of open qualification gates.

pub mod attention_context;
pub mod backend;
pub mod box_decision;
pub mod calibration_records;
pub mod catalog;
pub mod codec;
pub mod composite_score;
pub mod config;
pub mod decision;
pub mod embedding_recall;
pub mod error;
#[doc(hidden)]
pub mod fixture_clock;
pub mod ids;
pub mod influence;
pub mod last_seen;
pub mod memory_view_projection;
pub mod narrator_diary;
pub mod noul_screen;
pub mod paired_choice_eval;
pub mod prefix_compaction;
pub mod projected_planning;
pub mod reader_perspective;
pub mod recall_reinforcement;
pub mod recall_selection;
pub mod recorded_choice;
pub mod recorded_noul;
pub mod recorded_score;
pub mod reference;
pub mod retention_decay;
pub mod run_compaction;
pub mod score;
pub mod skill_capsule;
pub mod speech;
pub mod store;
pub mod surface;
#[doc(hidden)]
pub mod testing;
pub mod think_hygiene;
pub mod tool_overhead;
pub mod transport;
pub mod unbidden_recall;
pub mod watch_expr;
pub mod weighted_score;

pub use backend::{ActionRequest, Backend, BackendHealth, Native, ReadSnapshot, Sink};
pub use coglet_extension_catalog::{ContractProfile, TrustedExtensionCatalog};
pub use config::{AdapterFixture, Config, ExpressionState, GrantSpec, Limits, SpeechConfig};
pub use error::{ApiError, Code};
pub use reference::SemanticBackend;
pub use store::{Store, StoreError};
pub use surface::{Advertisement, KillSwitch, Surface};
pub use transport::ControlPeer;
