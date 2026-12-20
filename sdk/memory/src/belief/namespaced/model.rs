//! Wire data types of the namespaced claim API.

use serde::{Deserialize, Serialize};

/// Closed, bounded data check over a resolved value. Never executable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Check {
    Present,
    Equals { value: String },
    NotEquals { value: String },
    OneOf { values: Vec<String> },
    IntRange { min: i64, max: i64 },
}

/// Cash-out test: `check` must hold for the current resolution of a key.
/// Unset target fields default to the owning claim's own key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CashOut {
    #[serde(default)]
    pub entity: Option<String>,
    #[serde(default)]
    pub entity_id: Option<String>,
    #[serde(default)]
    pub attribute: Option<String>,
    pub check: Check,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    pub id: String,
    pub namespace: String,
    pub entity: String,
    #[serde(default)]
    pub entity_id: String,
    pub attribute: String,
    pub value: String,
    pub source: String,
    pub timestamp: u64,
    #[serde(default)]
    pub supersedes: Vec<String>,
    #[serde(default)]
    pub conflicts_with: Vec<String>,
    #[serde(default)]
    pub cash_out: Option<CashOut>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub namespace: String,
    pub entity: String,
    #[serde(default)]
    pub entity_id: Option<String>,
    pub attribute: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub id: String,
    pub entity_id: String,
    pub value: String,
    pub source: String,
    pub timestamp: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum AbstainReason {
    NoEvidence,
    AmbiguousEntity {
        entity_ids: Vec<String>,
        total: usize,
    },
    UnresolvedConflict {
        claim_ids: Vec<String>,
        total: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Resolution {
    Current { claim: View },
    Abstain { reason: AbstainReason },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Reject {
    InvalidField {
        field: String,
    },
    DuplicateId,
    UnknownEdgeTarget {
        id: String,
    },
    CrossNamespaceEdge {
        id: String,
    },
    /// Self edge: a claim cannot supersede or conflict with itself.
    Cycle {
        id: String,
    },
    /// Edge to a claim stamped later than the new claim. Edges only point at
    /// earlier appends that are not later in time, so the graph is acyclic.
    ForwardEdge {
        id: String,
    },
    AlreadySuperseded {
        id: String,
    },
    TooManyEdges,
    CapacityExceeded {
        limit: String,
    },
    /// A previously verified cash-out test would stop passing without an
    /// explicit supersession of the claim that carries it.
    InvariantViolated {
        claim_id: String,
    },
    /// The new claim's own cash-out test does not pass at write time.
    CashOutFailed,
}

/// Unresolved conflicts per 100 active claims, as integer milli-units
/// (`conflicts * 100_000 / active`; 0 when there are no active claims).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Density {
    pub active_claims: usize,
    pub unresolved_conflicts: usize,
    pub per_100_milli: u64,
}

/// Stored ledger bytes are not canonical or do not replay through `append`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Corrupt;
