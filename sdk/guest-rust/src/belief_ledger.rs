//! Opt-in local belief ledger. This module performs no I/O, inference or sensor checks.
//!
//! Observations and edges are immutable. Time is caller-supplied logical time, not a
//! wall clock; entity IDs are caller-owned exact identities (never inferred aliases).
//! Cash-out values are caller-supplied deterministic evaluations of the *proposed*
//! state. Matching bytes attest only to that input, not to real-world verification.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_RECORDS: usize = 256;
pub const MAX_EDGES: usize = 512;
pub const MAX_ID_BYTES: usize = 128;
pub const MAX_PAYLOAD_BYTES: usize = 4096;
pub const MAX_RESULT_BYTES: usize = 1024;
pub const MAX_RESULTS: usize = 4096;
pub const MAX_SNAPSHOT_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verification {
    /// Stable name of a deterministic check implemented by the caller, not code.
    pub check: String,
    pub expected: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub id: String,
    pub entity: String,
    pub predicate: String,
    pub value: String,
    /// Stable caller attribution, retained unchanged even after supersession.
    pub source: String,
    pub observed_at: u64,
    /// Optional caller verification; never implies the SDK consulted a sensor.
    #[serde(deserialize_with = "required_verification")]
    pub verified: Option<Verification>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Relation {
    Supersedes,
    Refutes,
    Conflicts,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edge {
    /// Superseding/refuting observation, or either endpoint of a conflict.
    pub from: String,
    pub to: String,
    pub relation: Relation,
    /// Edge applies at and after this caller-supplied logical time.
    pub effective_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CashOut {
    pub claim: String,
    pub check: String,
    pub result: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    pub observations: Vec<Observation>,
    pub edges: Vec<Edge>,
    pub cash_out: Vec<CashOut>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Limit,
    Invalid(&'static str),
    Duplicate,
    MissingEndpoint,
    Cycle,
    CashOutRequired(String),
    CashOutFailed(String),
    Snapshot,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Abstain {
    /// Caller has not supplied a unique exact entity identity.
    IdentityRequired,
    NoEvidence,
    /// Multiple live values or an explicit live conflict; IDs sorted lexically.
    Conflict(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution<'a> {
    /// All live observations agree, with every source still available.
    Belief(Vec<&'a Observation>),
    Abstain(Abstain),
}

/// Exact integer diagnostic: unresolved conflicting active observations / all active
/// observations at `at`. A claim counts once even if it has several conflicts.
/// Includes unequal values for the same exact entity/predicate and explicit edges.
/// No inferred cross-entity collision. Empty ledger: 0/0, reported as 0 per 100.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Density {
    pub conflicting: usize,
    pub active: usize,
}
impl Density {
    pub fn per_100(self) -> f64 {
        if self.active == 0 {
            0.0
        } else {
            100.0 * self.conflicting as f64 / self.active as f64
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ledger {
    batches: Vec<Batch>,
    observations: Vec<Observation>,
    edges: Vec<Edge>,
    results: usize,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u32,
    batches: Vec<Batch>,
}

// deserialize_with makes even this nullable field mandatory during strict replay.
fn required_verification<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Verification>, D::Error> {
    Option::<Verification>::deserialize(d)
}

fn bounded(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max
}

impl Ledger {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn observations(&self) -> &[Observation] {
        &self.observations
    }

    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }

    /// Validate the entire proposed state and commit once. Failure leaves `self`
    /// byte-for-byte replay-equivalent. Every previously unretired verified claim
    /// needs a matching result, unless a new explicit Supersedes/Refutes edge retires
    /// it. Every newly verified claim needs a matching result, even if retired.
    /// No automatic conflict detection at write, callbacks, SQL, or external reads.
    pub fn append(&mut self, batch: Batch) -> Result<(), Error> {
        if batch.observations.is_empty() && batch.edges.is_empty() {
            return Err(Error::Invalid("empty mutation"));
        }
        if batch.observations.len() > MAX_RECORDS - self.observations.len()
            || batch.edges.len() > MAX_EDGES - self.edges.len()
            || batch.cash_out.len() > MAX_RESULTS - self.results
        {
            return Err(Error::Limit);
        }
        let mut next = self.clone();
        next.observations.extend(batch.observations.iter().cloned());
        next.edges.extend(batch.edges.iter().cloned());
        next.validate_graph()?;
        let mut results = BTreeMap::new();
        for result in &batch.cash_out {
            if !bounded(&result.claim, MAX_ID_BYTES)
                || !bounded(&result.check, MAX_ID_BYTES)
                || !bounded(&result.result, MAX_RESULT_BYTES)
            {
                return Err(Error::Invalid("cash-out"));
            }
            if results.insert(result.claim.as_str(), result).is_some() {
                return Err(Error::Duplicate);
            }
            let claim = next
                .observations
                .iter()
                .find(|c| c.id == result.claim)
                .ok_or(Error::Invalid("cash-out claim"))?;
            if claim.verified.as_ref().map(|v| v.check.as_str()) != Some(&result.check) {
                return Err(Error::Invalid("cash-out check"));
            }
        }
        for (index, claim) in next.observations.iter().enumerate() {
            let Some(verification) = &claim.verified else {
                continue;
            };
            let new = index >= self.observations.len();
            let was_retired = self.retired(&claim.id, u64::MAX);
            let retired = next.retired(&claim.id, u64::MAX);
            if new || (!was_retired && !retired) {
                let result = results
                    .get(claim.id.as_str())
                    .ok_or_else(|| Error::CashOutRequired(claim.id.clone()))?;
                if result.result != verification.expected {
                    return Err(Error::CashOutFailed(claim.id.clone()));
                }
            }
        }
        next.results += batch.cash_out.len();
        next.batches.push(batch);
        // Bound persisted total payload including retained cash-out history.
        next.snapshot()?;
        *self = next;
        Ok(())
    }

    fn validate_graph(&self) -> Result<(), Error> {
        let mut claims = BTreeMap::new();
        for claim in &self.observations {
            if [&claim.id, &claim.entity, &claim.predicate, &claim.source]
                .iter()
                .any(|s| !bounded(s, MAX_ID_BYTES))
                || !bounded(&claim.value, MAX_PAYLOAD_BYTES)
            {
                return Err(Error::Invalid("observation"));
            }
            if let Some(v) = &claim.verified
                && (!bounded(&v.check, MAX_ID_BYTES) || !bounded(&v.expected, MAX_RESULT_BYTES))
            {
                return Err(Error::Invalid("verification"));
            }
            if claims.insert(claim.id.as_str(), claim).is_some() {
                return Err(Error::Duplicate);
            }
        }
        let mut seen = BTreeSet::new();
        let mut degrees: BTreeMap<&str, usize> = claims.keys().map(|id| (*id, 0)).collect();
        let mut children: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for edge in &self.edges {
            let a = claims
                .get(edge.from.as_str())
                .ok_or(Error::MissingEndpoint)?;
            let b = claims.get(edge.to.as_str()).ok_or(Error::MissingEndpoint)?;
            if a.id == b.id
                || a.entity != b.entity
                || a.predicate != b.predicate
                || edge.effective_at < a.observed_at.max(b.observed_at)
            {
                return Err(Error::Invalid("edge scope/time"));
            }
            let pair = if edge.relation == Relation::Conflicts && edge.from > edge.to {
                (&edge.to, &edge.from)
            } else {
                (&edge.from, &edge.to)
            };
            // A relation cannot be repeated later to inflate diagnostics/history.
            if !seen.insert((pair.0, pair.1, edge.relation)) {
                return Err(Error::Duplicate);
            }
            if edge.relation != Relation::Conflicts {
                *degrees
                    .get_mut(edge.to.as_str())
                    .expect("validated endpoint") += 1;
                children.entry(&edge.from).or_default().push(&edge.to);
            }
        }
        let mut ready: Vec<&str> = degrees
            .iter()
            .filter_map(|(id, n)| (*n == 0).then_some(*id))
            .collect();
        let mut visited = 0;
        while let Some(id) = ready.pop() {
            visited += 1;
            for child in children.get(id).into_iter().flatten() {
                let n = degrees.get_mut(child).expect("validated endpoint");
                *n -= 1;
                if *n == 0 {
                    ready.push(child);
                }
            }
        }
        if visited != claims.len() {
            return Err(Error::Cycle);
        }
        Ok(())
    }

    fn retired(&self, id: &str, at: u64) -> bool {
        self.edges
            .iter()
            .any(|e| e.to == id && e.effective_at <= at && e.relation != Relation::Conflicts)
    }

    fn active(&self, at: u64) -> Vec<&Observation> {
        let mut active: Vec<_> = self
            .observations
            .iter()
            .filter(|c| c.observed_at <= at && !self.retired(&c.id, at))
            .collect();
        active.sort_by(|a, b| a.id.cmp(&b.id));
        active
    }

    fn conflicting(&self, a: &Observation, b: &Observation, at: u64) -> bool {
        a.entity == b.entity
            && a.predicate == b.predicate
            && (a.value != b.value
                || self.edges.iter().any(|e| {
                    e.relation == Relation::Conflicts
                        && e.effective_at <= at
                        && ((e.from == a.id && e.to == b.id) || (e.to == a.id && e.from == b.id))
                }))
    }

    /// Exact identity plus logical time are mandatory; `None` explicitly abstains.
    /// Newer timestamps alone never select a winner. Supersession/refutation is
    /// effective only at its recorded time and never deletes historical evidence.
    pub fn resolve(&self, entity: Option<&str>, predicate: &str, at: u64) -> Resolution<'_> {
        let Some(entity) = entity.filter(|s| !s.is_empty()) else {
            return Resolution::Abstain(Abstain::IdentityRequired);
        };
        let active: Vec<_> = self
            .active(at)
            .into_iter()
            .filter(|c| c.entity == entity && c.predicate == predicate)
            .collect();
        if active.is_empty() {
            return Resolution::Abstain(Abstain::NoEvidence);
        }
        if pairs(&active, |a, b| self.conflicting(a, b, at))
            .next()
            .is_some()
        {
            return Resolution::Abstain(Abstain::Conflict(
                active.iter().map(|c| c.id.clone()).collect(),
            ));
        }
        Resolution::Belief(active)
    }

    pub fn contradiction_density(&self, at: u64) -> Density {
        let active = self.active(at);
        let mut conflicting = BTreeSet::new();
        for (i, j) in pairs(&active, |a, b| self.conflicting(a, b, at)) {
            conflicting.insert(&active[i].id);
            conflicting.insert(&active[j].id);
        }
        Density {
            conflicting: conflicting.len(),
            active: active.len(),
        }
    }

    /// Versioned local JSON event history, deterministic for the same append order.
    pub fn snapshot(&self) -> Result<Vec<u8>, Error> {
        let bytes = serde_json::to_vec(&Snapshot {
            version: 1,
            batches: self.batches.clone(),
        })
        .map_err(|_| Error::Snapshot)?;
        if bytes.len() > MAX_SNAPSHOT_BYTES {
            return Err(Error::Limit);
        }
        Ok(bytes)
    }

    /// Untrusted local bytes are bounded before decoding, then every transaction is
    /// replayed through the same checks. No partial state escapes a failed reload.
    pub fn reload(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_SNAPSHOT_BYTES {
            return Err(Error::Limit);
        }
        // Derived serde structs also accept positional arrays and unit enums may
        // accept object forms. This JSON snapshot contract requires named objects
        // and string relations. Decode typed first to reject duplicate fields;
        // decoding only into Value would silently discard those duplicates.
        let snapshot: Snapshot = serde_json::from_slice(bytes).map_err(|_| Error::Snapshot)?;
        let shape: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|_| Error::Snapshot)?;
        if !snapshot_shape(&shape) {
            return Err(Error::Snapshot);
        }
        if snapshot.version != 1 || snapshot.batches.len() > MAX_RECORDS + MAX_EDGES {
            return Err(Error::Snapshot);
        }
        let mut ledger = Self::new();
        for batch in snapshot.batches {
            ledger.append(batch)?;
        }
        Ok(ledger)
    }
}
fn pairs<'a>(
    claims: &'a [&Observation],
    conflict: impl Fn(&Observation, &Observation) -> bool + Copy + 'a,
) -> impl Iterator<Item = (usize, usize)> + 'a {
    (0..claims.len()).flat_map(move |i| {
        (i + 1..claims.len()).filter_map(move |j| conflict(claims[i], claims[j]).then_some((i, j)))
    })
}
fn snapshot_shape(value: &serde_json::Value) -> bool {
    use serde_json::Value;
    fn records(value: &Value, field: &str, valid: impl Fn(&Value) -> bool) -> bool {
        value
            .get(field)
            .and_then(Value::as_array)
            .is_some_and(|values| values.iter().all(valid))
    }
    value.is_object()
        && records(value, "batches", |b| {
            b.is_object()
                && records(b, "observations", |c| {
                    c.is_object()
                        && c.get("verified")
                            .is_some_and(|v| v.is_null() || v.is_object())
                })
                && records(b, "edges", |e| {
                    e.is_object() && e.get("relation").is_some_and(Value::is_string)
                })
                && records(b, "cash_out", Value::is_object)
        })
}
