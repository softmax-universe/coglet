//! Read-time conflict graph, resolution, density and cash-out checks.

use super::super::graph;
use super::ledger::Ledger;
use super::model::{AbstainReason, Check, Claim, Density, Query, Resolution, View};
use super::validate::MAX_REPLY_IDS;
use std::collections::BTreeSet;

impl Ledger {
    fn same_key(a: &Claim, b: &Claim) -> bool {
        a.namespace == b.namespace
            && a.entity == b.entity
            && a.entity_id == b.entity_id
            && a.attribute == b.attribute
    }
    /// Unordered pairs of active claims that disagree: same key with different
    /// values, or an explicit `conflicts_with` edge between two active claims.
    fn conflict_pairs(&self, namespace: Option<&str>) -> Vec<(usize, usize)> {
        let active: Vec<_> = (0..self.claims.len())
            .filter(|&i| self.active(i) && namespace.is_none_or(|n| self.claims[i].namespace == n))
            .collect();
        graph::pairs(&active, |&i, &j| self.conflicting(i, j))
            .map(|(i, j)| (active[i], active[j]))
            .collect()
    }

    pub(super) fn conflicting(&self, i: usize, j: usize) -> bool {
        let (a, b) = (&self.claims[i], &self.claims[j]);
        graph::conflicts(
            a.namespace == b.namespace,
            Self::same_key(a, b),
            a.value != b.value,
            a.conflicts_with.contains(&b.id) || b.conflicts_with.contains(&a.id),
        )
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
                if self.conflicting(i, j) {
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

    pub(super) fn passes(&self, c: &Claim) -> bool {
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
}
