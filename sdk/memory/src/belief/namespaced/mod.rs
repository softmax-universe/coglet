//! Namespaced claim API for the shared belief ledger.
//!
//! This preserves the memory guest wire format, built-in data checks and canonical
//! replay. Unlike the timed batch API, edges may span keys within a namespace,
//! density counts conflicting pairs, and equal values select one latest source.
//!
//! Guest-local data semantics only. The ledger is a bounded, append-only list
//! of source-attributed claims with explicit `supersedes` / `conflicts_with`
//! edges. It never overwrites a claim, never calls a host, sensor, shell,
//! network or model, and grants no cross-coglet access. Cash-out predicates are
//! closed, bounded *data* checks over the ledger's own resolved values.
//!
//! Persistence rides in the memory guest's existing owned `/data` state file:
//! the claim list is serialized there and restored by replaying every append,
//! so a restored ledger is always one that the append rules could have produced.

mod command;
mod ledger;
mod model;
mod read;
mod validate;

pub use command::{BeliefCommand, BeliefReply, Entry, apply};
pub use ledger::Ledger;
pub use model::{
    AbstainReason, CashOut, Check, Claim, Corrupt, Density, Query, Reject, Resolution, View,
};
pub use validate::{
    MAX_CASH_OUTS, MAX_CLAIMS, MAX_EDGES, MAX_EDGES_PER_CLAIM, MAX_LEDGER_BYTES, MAX_NAMESPACES,
    MAX_ONE_OF, MAX_REPLY_IDS,
};
