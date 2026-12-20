//! Append-only claim ledger: atomic append, canonical encode/decode.

use super::model::{Claim, Corrupt, Reject};
use super::validate::{
    MAX_CASH_OUTS, MAX_CLAIMS, MAX_EDGES, MAX_LEDGER_BYTES, MAX_NAMESPACES, bad, validate_shape,
};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ledger {
    pub(super) claims: Vec<Claim>,
    pub(super) superseded: BTreeSet<usize>,
    /// Exact canonical encoded length, maintained incrementally.
    pub(super) bytes: usize,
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
    pub(super) fn position(&self, id: &str) -> Option<usize> {
        self.claims.iter().position(|c| c.id == id)
    }
    pub(super) fn active(&self, i: usize) -> bool {
        !self.superseded.contains(&i)
    }
    pub(super) fn edges(&self) -> usize {
        self.claims
            .iter()
            .map(|c| c.supersedes.len() + c.conflicts_with.len())
            .sum()
    }

    /// Append one claim atomically. On any rejection `self` is unchanged.
    pub fn append(&mut self, claim: Claim) -> Result<(), Reject> {
        validate_shape(&claim)?;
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
