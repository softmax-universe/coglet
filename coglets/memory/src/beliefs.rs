//! DISCERN-style belief ledger: preserve at write, resolve at read.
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
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const MAX_CLAIMS: usize = 256;
pub const MAX_NAMESPACES: usize = 16;
pub const MAX_EDGES: usize = 512;
pub const MAX_EDGES_PER_CLAIM: usize = 8;
pub const MAX_ONE_OF: usize = 8;
/// Bounds replay cost: each append re-verifies every active cash-out claim.
pub const MAX_CASH_OUTS: usize = 32;
pub const MAX_LEDGER_BYTES: usize = 128 * 1024;
pub const MAX_REPLY_IDS: usize = 8;
const MAX_ID: usize = 64;
const MAX_NAME: usize = 128;
const MAX_VALUE: usize = 256;

/// Closed, bounded data check over a resolved value. Never executable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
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
#[serde(tag = "why", rename_all = "snake_case", deny_unknown_fields)]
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
#[serde(tag = "result", rename_all = "snake_case", deny_unknown_fields)]
pub enum Resolution {
    Current { claim: View },
    Abstain { reason: AbstainReason },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case", deny_unknown_fields)]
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ledger {
    claims: Vec<Claim>,
    superseded: BTreeSet<usize>,
    /// Exact canonical encoded length, maintained incrementally.
    bytes: usize,
}

fn bounded(s: &str, max: usize, allow_empty: bool) -> bool {
    (allow_empty || !s.is_empty()) && s.len() <= max && !s.chars().any(|c| c.is_control())
}
fn bad(field: &str) -> Reject {
    Reject::InvalidField {
        field: field.into(),
    }
}

impl Ledger {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn claims(&self) -> &[Claim] {
        &self.claims
    }
    pub fn len(&self) -> usize {
        self.claims.len()
    }
    pub fn is_empty(&self) -> bool {
        self.claims.is_empty()
    }
    fn position(&self, id: &str) -> Option<usize> {
        self.claims.iter().position(|c| c.id == id)
    }
    fn active(&self, i: usize) -> bool {
        !self.superseded.contains(&i)
    }
    fn edges(&self) -> usize {
        self.claims
            .iter()
            .map(|c| c.supersedes.len() + c.conflicts_with.len())
            .sum()
    }
    fn same_key(a: &Claim, b: &Claim) -> bool {
        a.namespace == b.namespace
            && a.entity == b.entity
            && a.entity_id == b.entity_id
            && a.attribute == b.attribute
    }
    /// Unordered pairs of active claims that disagree: same key with different
    /// values, or an explicit `conflicts_with` edge between two active claims.
    fn conflict_pairs(&self, namespace: Option<&str>) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        for i in 0..self.claims.len() {
            if !self.active(i) || namespace.is_some_and(|n| self.claims[i].namespace != n) {
                continue;
            }
            for j in i + 1..self.claims.len() {
                if !self.active(j) || self.claims[i].namespace != self.claims[j].namespace {
                    continue;
                }
                let (a, b) = (&self.claims[i], &self.claims[j]);
                let explicit = a.conflicts_with.contains(&b.id) || b.conflicts_with.contains(&a.id);
                if explicit || (Self::same_key(a, b) && a.value != b.value) {
                    out.push((i, j));
                }
            }
        }
        out
    }

    pub fn density(&self, namespace: &str) -> Density {
        let active = (0..self.claims.len())
            .filter(|&i| self.active(i) && self.claims[i].namespace == namespace)
            .count();
        let conflicts = self.conflict_pairs(Some(namespace)).len();
        Density {
            active_claims: active,
            unresolved_conflicts: conflicts,
            per_100_milli: if active == 0 {
                0
            } else {
                (conflicts as u64) * 100_000 / active as u64
            },
        }
    }

    pub fn resolve(&self, q: &Query) -> Resolution {
        let group: Vec<usize> = (0..self.claims.len())
            .filter(|&i| {
                let c = &self.claims[i];
                self.active(i)
                    && c.namespace == q.namespace
                    && c.entity == q.entity
                    && c.attribute == q.attribute
                    && q.entity_id.as_ref().is_none_or(|id| *id == c.entity_id)
            })
            .collect();
        if group.is_empty() {
            return Resolution::Abstain {
                reason: AbstainReason::NoEvidence,
            };
        }
        let ids: BTreeSet<&String> = group.iter().map(|&i| &self.claims[i].entity_id).collect();
        if ids.len() > 1 {
            return Resolution::Abstain {
                reason: AbstainReason::AmbiguousEntity {
                    total: ids.len(),
                    entity_ids: ids.into_iter().take(MAX_REPLY_IDS).cloned().collect(),
                },
            };
        }
        let mut involved = BTreeSet::new();
        for &i in &group {
            let a = &self.claims[i];
            for (j, b) in self.claims.iter().enumerate() {
                if i == j || !self.active(j) || a.namespace != b.namespace {
                    continue;
                }
                let explicit = a.conflicts_with.contains(&b.id) || b.conflicts_with.contains(&a.id);
                if explicit || (Self::same_key(a, b) && a.value != b.value) {
                    involved.insert(a.id.clone());
                    involved.insert(b.id.clone());
                }
            }
        }
        if !involved.is_empty() {
            return Resolution::Abstain {
                reason: AbstainReason::UnresolvedConflict {
                    total: involved.len(),
                    claim_ids: involved.into_iter().take(MAX_REPLY_IDS).collect(),
                },
            };
        }
        // Equal values: latest timestamp wins, later append breaks ties.
        let best = group
            .iter()
            .copied()
            .max_by_key(|&i| (self.claims[i].timestamp, i))
            .expect("non-empty group");
        let c = &self.claims[best];
        Resolution::Current {
            claim: View {
                id: c.id.clone(),
                entity_id: c.entity_id.clone(),
                value: c.value.clone(),
                source: c.source.clone(),
                timestamp: c.timestamp,
            },
        }
    }

    fn passes(&self, c: &Claim) -> bool {
        let Some(co) = &c.cash_out else { return true };
        let q = Query {
            namespace: c.namespace.clone(),
            entity: co.entity.clone().unwrap_or_else(|| c.entity.clone()),
            entity_id: Some(co.entity_id.clone().unwrap_or_else(|| c.entity_id.clone())),
            attribute: co.attribute.clone().unwrap_or_else(|| c.attribute.clone()),
        };
        let Resolution::Current { claim } = self.resolve(&q) else {
            return false;
        };
        match &co.check {
            Check::Present => true,
            Check::Equals { value } => claim.value == *value,
            Check::NotEquals { value } => claim.value != *value,
            Check::OneOf { values } => values.contains(&claim.value),
            Check::IntRange { min, max } => claim
                .value
                .parse::<i64>()
                .is_ok_and(|v| *min <= v && v <= *max),
        }
    }

    fn validate_shape(c: &Claim) -> Result<(), Reject> {
        for (name, s, max, empty) in [
            ("id", &c.id, MAX_ID, false),
            ("namespace", &c.namespace, MAX_ID, false),
            ("entity", &c.entity, MAX_NAME, false),
            ("entity_id", &c.entity_id, MAX_ID, true),
            ("attribute", &c.attribute, MAX_NAME, false),
            ("value", &c.value, MAX_VALUE, true),
            ("source", &c.source, MAX_NAME, false),
        ] {
            if !bounded(s, max, empty) {
                return Err(bad(name));
            }
        }
        if c.supersedes.len() + c.conflicts_with.len() > MAX_EDGES_PER_CLAIM {
            return Err(Reject::TooManyEdges);
        }
        for (field, ids) in [
            ("supersedes", &c.supersedes),
            ("conflicts_with", &c.conflicts_with),
        ] {
            let unique: BTreeSet<&String> = ids.iter().collect();
            if unique.len() != ids.len() || ids.iter().any(|i| !bounded(i, MAX_ID, false)) {
                return Err(bad(field));
            }
        }
        if let Some(co) = &c.cash_out {
            for (field, v) in [
                ("cash_out.entity", &co.entity),
                ("cash_out.entity_id", &co.entity_id),
                ("cash_out.attribute", &co.attribute),
            ] {
                if let Some(s) = v
                    && !bounded(s, MAX_NAME, field == "cash_out.entity_id")
                {
                    return Err(bad(field));
                }
            }
            let ok = match &co.check {
                Check::Present => true,
                Check::Equals { value } | Check::NotEquals { value } => {
                    bounded(value, MAX_VALUE, true)
                }
                Check::OneOf { values } => {
                    !values.is_empty()
                        && values.len() <= MAX_ONE_OF
                        && values.iter().all(|v| bounded(v, MAX_VALUE, true))
                }
                Check::IntRange { min, max } => min <= max,
            };
            if !ok {
                return Err(bad("cash_out.check"));
            }
        }
        Ok(())
    }

    /// Append one claim atomically. On any rejection `self` is unchanged.
    pub fn append(&mut self, claim: Claim) -> Result<(), Reject> {
        Self::validate_shape(&claim)?;
        if self.position(&claim.id).is_some() {
            return Err(Reject::DuplicateId);
        }
        if self.claims.len() >= MAX_CLAIMS {
            return Err(Reject::CapacityExceeded {
                limit: "claims".into(),
            });
        }
        if self.edges() + claim.supersedes.len() + claim.conflicts_with.len() > MAX_EDGES {
            return Err(Reject::CapacityExceeded {
                limit: "edges".into(),
            });
        }
        if !self.claims.iter().any(|c| c.namespace == claim.namespace)
            && self
                .claims
                .iter()
                .map(|c| &c.namespace)
                .collect::<BTreeSet<_>>()
                .len()
                >= MAX_NAMESPACES
        {
            return Err(Reject::CapacityExceeded {
                limit: "namespaces".into(),
            });
        }
        let mut newly_superseded = BTreeSet::new();
        for id in claim.supersedes.iter().chain(&claim.conflicts_with) {
            if *id == claim.id {
                return Err(Reject::Cycle { id: id.clone() });
            }
            let Some(i) = self.position(id) else {
                return Err(Reject::UnknownEdgeTarget { id: id.clone() });
            };
            if self.claims[i].namespace != claim.namespace {
                return Err(Reject::CrossNamespaceEdge { id: id.clone() });
            }
            // Edges point only at earlier appends and never forward in time,
            // so the supersession graph is acyclic by construction.
            if self.claims[i].timestamp > claim.timestamp {
                return Err(Reject::ForwardEdge { id: id.clone() });
            }
            if claim.supersedes.contains(id) {
                if !self.active(i) {
                    return Err(Reject::AlreadySuperseded { id: id.clone() });
                }
                newly_superseded.insert(i);
            }
        }
        if claim.cash_out.is_some()
            && self.claims.iter().filter(|c| c.cash_out.is_some()).count() >= MAX_CASH_OUTS
        {
            return Err(Reject::CapacityExceeded {
                limit: "cash_outs".into(),
            });
        }
        let size = serde_json::to_vec(&claim).map_err(|_| bad("claim"))?.len();
        let bytes = if self.claims.is_empty() {
            2 + size
        } else {
            self.bytes + 1 + size
        };
        if bytes > MAX_LEDGER_BYTES {
            return Err(Reject::CapacityExceeded {
                limit: "bytes".into(),
            });
        }
        // Verified claims before the update: active, carry a test, and pass.
        let verified: Vec<usize> = (0..self.claims.len())
            .filter(|&i| {
                self.active(i) && self.claims[i].cash_out.is_some() && self.passes(&self.claims[i])
            })
            .collect();
        // Apply in place, then roll back on any rejection (state unchanged).
        let before_bytes = self.bytes;
        self.superseded.extend(newly_superseded.iter().copied());
        self.claims.push(claim);
        self.bytes = bytes;
        let mut failure = None;
        for i in verified {
            if self.active(i) && !self.passes(&self.claims[i]) {
                failure = Some(Reject::InvariantViolated {
                    claim_id: self.claims[i].id.clone(),
                });
                break;
            }
        }
        if failure.is_none() && !self.passes(self.claims.last().expect("pushed")) {
            failure = Some(Reject::CashOutFailed);
        }
        if let Some(reject) = failure {
            self.claims.pop();
            for i in &newly_superseded {
                self.superseded.remove(i);
            }
            self.bytes = before_bytes;
            return Err(reject);
        }
        Ok(())
    }

    pub fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(&self.claims).expect("claims serialize")
    }

    /// Canonical decode: replays every append so invariants, edge bounds and
    /// acyclicity are re-proved rather than trusted from the bytes.
    pub fn decode(bytes: &[u8]) -> Result<Self, Corrupt> {
        if bytes.len() > MAX_LEDGER_BYTES {
            return Err(Corrupt);
        }
        let claims: Vec<Claim> = serde_json::from_slice(bytes).map_err(|_| Corrupt)?;
        let ledger = Self::from_claims(claims)?;
        if ledger.encode() != bytes {
            return Err(Corrupt);
        }
        Ok(ledger)
    }
    /// Replay `claims` through `append`; the claim list must itself be canonical.
    pub fn from_claims(claims: Vec<Claim>) -> Result<Self, Corrupt> {
        let expected = serde_json::to_vec(&claims).map_err(|_| Corrupt)?;
        let mut ledger = Self::new();
        for c in claims {
            ledger.append(c).map_err(|_| Corrupt)?;
        }
        if ledger.encode() != expected {
            return Err(Corrupt);
        }
        Ok(ledger)
    }
}

/// Parsed belief commands; the wire form is the memory guest's `op` envelope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BeliefCommand {
    Append(Box<Claim>),
    Resolve(Query),
    Density(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BeliefReply {
    Appended { id: String, claims: usize },
    Rejected { reject: Reject },
    Resolved { resolution: Resolution },
    Density { density: Density },
}

/// Apply one command. Only `BeliefAppend` can mutate, and only atomically.
pub fn apply(ledger: &mut Ledger, command: BeliefCommand) -> BeliefReply {
    match command {
        BeliefCommand::Append(claim) => {
            let claim = *claim;
            let id = claim.id.clone();
            match ledger.append(claim) {
                Ok(()) => BeliefReply::Appended {
                    id,
                    claims: ledger.len(),
                },
                Err(reject) => BeliefReply::Rejected { reject },
            }
        }
        BeliefCommand::Resolve(query) => BeliefReply::Resolved {
            resolution: ledger.resolve(&query),
        },
        BeliefCommand::Density(namespace) => {
            if !bounded(&namespace, MAX_ID, false) {
                return BeliefReply::Rejected {
                    reject: bad("namespace"),
                };
            }
            BeliefReply::Density {
                density: ledger.density(&namespace),
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub inbox_id: String,
    pub reply: BeliefReply,
}
