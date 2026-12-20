//! Zero-model evidence of missing sensing. Contradictory outcomes are a signal,
//! not proof of causation: stochastic worlds can produce the same evidence.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_GROUPS: usize = 128;
const MAX_BACKOFF: u64 = 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Surveyor {
    groups: BTreeMap<String, Group>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Group {
    outcome: String,
    next_report: u64,
    backoff: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MissingSensing {
    pub sensed_hash: String,
    pub action_hash: String,
    pub first_outcome: String,
    pub other_outcome: String,
}
impl Surveyor {
    /// Inputs are fixed-size SHA-256 identities, not unbounded raw frames. At
    /// capacity retain existing groups; never evict a group's backoff fence.
    pub fn observe(
        &mut self,
        sensed: &str,
        action: &str,
        outcome: &str,
        tick: u64,
    ) -> Option<MissingSensing> {
        let valid = |s: &str| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        if ![sensed, action, outcome].into_iter().all(valid) {
            return None;
        }
        let key = format!("{sensed}:{action}");
        if !self.groups.contains_key(&key) && self.groups.len() >= MAX_GROUPS {
            return None;
        }
        let group = self.groups.entry(key).or_insert_with(|| Group {
            outcome: outcome.into(),
            next_report: 0,
            backoff: 1,
        });
        if group.outcome == outcome || tick < group.next_report {
            return None;
        }
        group.next_report = tick.saturating_add(group.backoff);
        group.backoff = group.backoff.saturating_mul(2).min(MAX_BACKOFF);
        Some(MissingSensing {
            sensed_hash: sensed.into(),
            action_hash: action.into(),
            first_outcome: group.outcome.clone(),
            other_outcome: outcome.into(),
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contradiction_backoff_and_reopen() {
        let (s, a, o, p) = (
            "a".repeat(64),
            "b".repeat(64),
            "c".repeat(64),
            "d".repeat(64),
        );
        let mut detector = Surveyor::default();
        assert!(detector.observe(&s, &a, &o, 0).is_none());
        assert!(detector.observe(&s, &a, &o, 1).is_none());
        assert!(detector.observe(&s, &a, &p, 2).is_some());
        assert!(detector.observe(&s, &a, &p, 2).is_none());
        assert!(detector.observe(&s, &a, &p, 3).is_some());
        let bytes = serde_json::to_vec(&detector).unwrap();
        let mut detector: Surveyor = serde_json::from_slice(&bytes).unwrap();
        assert!(detector.observe(&s, &a, &p, 4).is_none());
        assert!(detector.observe(&s, &a, &p, 5).is_some());
        assert!(detector.observe(&a, &s, &o, 6).is_none());
        assert!(detector.observe("bad", &a, &o, 9).is_none());
    }
}
