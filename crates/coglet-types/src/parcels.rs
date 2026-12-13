//! Bounded private multi-body application state; not a frozen wire protocol.
use serde::{Deserialize, Serialize};

pub const MAX_WORKERS: usize = 16;
pub const MAX_PARCELS: usize = 128;

/// Half-open integer box in a named space. Touching edges do not overlap.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub space: String,
    pub min: [i64; 3],
    pub max: [i64; 3],
}
impl Region {
    pub fn valid(&self) -> bool {
        bounded(&self.space) && (0..3).all(|i| self.min[i] < self.max[i])
    }
    pub fn overlaps(&self, other: &Self) -> bool {
        self.space == other.space
            && (0..3).all(|i| self.min[i] < other.max[i] && other.min[i] < self.max[i])
    }
}
pub fn bounded(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn half_open_regions_reject_overlap_but_allow_neighbors() {
        let a = Region {
            space: "world".into(),
            min: [0; 3],
            max: [2; 3],
        };
        let mut b = a.clone();
        assert!(a.valid() && a.overlaps(&b));
        b.min[0] = 2;
        b.max[0] = 3;
        assert!(!a.overlaps(&b));
        b.min[0] = 3;
        assert!(!b.valid());
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parcel {
    pub id: String,
    pub skill: String,
    pub region: Region,
    /// Exclusive non-spatial resources (inventory, work item, tool, etc.).
    pub resources: Vec<String>,
}
impl Parcel {
    pub fn valid(&self) -> bool {
        bounded(&self.id)
            && bounded(&self.skill)
            && self.region.valid()
            && self.resources.len() <= 16
            && self.resources.iter().all(|r| bounded(r))
            && self
                .resources
                .iter()
                .enumerate()
                .all(|(i, r)| !self.resources[..i].contains(r))
    }
    pub fn conflicts(&self, other: &Self) -> bool {
        self.region.overlaps(&other.region)
            || self.resources.iter().any(|r| other.resources.contains(r))
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    pub worker: String,
    pub body: String,
    pub lease: u64,
    pub memory: String,
    pub parcel: Parcel,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Pending,
    Running,
    Cancelling,
    Completed,
    Failed,
    Cancelled,
}
impl Phase {
    pub fn reserved(self) -> bool {
        matches!(self, Self::Running | Self::Cancelling)
    }
    pub fn terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub parcel: Parcel,
    pub phase: Phase,
    pub assignment: Option<Assignment>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parcels {
    pub entries: Vec<Entry>,
    pub next_lease: u64,
}
impl Parcels {
    /// Atomic admission. Lifetime IDs are never evicted or reused.
    pub fn submit(&mut self, parcels: Vec<Parcel>) -> bool {
        if parcels.is_empty()
            || self.entries.len().saturating_add(parcels.len()) > MAX_PARCELS
            || parcels.iter().enumerate().any(|(i, p)| {
                !p.valid()
                    || parcels[..i].iter().any(|q| p.id == q.id || p.conflicts(q))
                    || self.entries.iter().any(|e| {
                        e.parcel.id == p.id || (!e.phase.terminal() && p.conflicts(&e.parcel))
                    })
            })
        {
            return false;
        }
        self.entries.extend(parcels.into_iter().map(|parcel| Entry {
            parcel,
            phase: Phase::Pending,
            assignment: None,
        }));
        true
    }
    pub fn idle(&self, worker: &str) -> bool {
        !self.entries.iter().any(|e| {
            e.phase.reserved() && e.assignment.as_ref().is_some_and(|a| a.worker == worker)
        })
    }
    pub fn assign(
        &mut self,
        index: usize,
        worker: &str,
        body: &str,
        memory: &str,
    ) -> Option<Assignment> {
        if !bounded(worker)
            || !bounded(body)
            || !bounded(memory)
            || !self.idle(worker)
            || self.entries.get(index)?.phase != Phase::Pending
        {
            return None;
        }
        self.next_lease = self.next_lease.checked_add(1)?;
        let e = &mut self.entries[index];
        let a = Assignment {
            worker: worker.into(),
            body: body.into(),
            lease: self.next_lease,
            memory: memory.into(),
            parcel: e.parcel.clone(),
        };
        e.assignment = Some(a.clone());
        e.phase = Phase::Running;
        Some(a)
    }
    pub fn cancel(&mut self, a: &Assignment) -> bool {
        let Some(e) = self
            .entries
            .iter_mut()
            .find(|e| e.assignment.as_ref() == Some(a) && e.phase == Phase::Running)
        else {
            return false;
        };
        e.phase = Phase::Cancelling;
        true
    }
    /// Caller authenticates the installed worker source before calling this.
    /// Completion while cancelling cannot prove the cancel operation drained.
    pub fn receipt(&mut self, a: &Assignment, outcome: Outcome) -> bool {
        let Some(e) = self
            .entries
            .iter_mut()
            .find(|e| e.assignment.as_ref() == Some(a))
        else {
            return false;
        };
        e.phase = match (e.phase, outcome) {
            (Phase::Running, Outcome::Completed) => Phase::Completed,
            (Phase::Running, Outcome::Failed) => Phase::Failed,
            (Phase::Cancelling, Outcome::Drained) => Phase::Cancelled,
            _ => return false,
        };
        true
    }
    pub fn completed(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.phase == Phase::Completed)
            .count()
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Completed,
    Failed,
    Drained,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub assignment: Assignment,
    pub outcome: Outcome,
}
