//! Situation-local retry accounting. Independent of immediate surprise bans.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_SITUATIONS: usize = 32;
const MAX_ACTIONS: usize = 64;
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tried {
    situations: BTreeMap<String, Situation>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Situation {
    actions: BTreeMap<String, Attempts>,
    kinds: BTreeMap<String, Attempts>,
    asks: Vec<u64>,
    last: u64,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Attempts {
    verified: bool,
    failures: u64,
    last: u64,
}
impl Attempts {
    fn note(&mut self, verified: bool, tick: u64) {
        if tick.saturating_sub(self.last) >= 3000 {
            *self = Self::default();
        }
        self.last = tick;
        self.verified |= verified;
        self.failures = if verified {
            0
        } else {
            self.failures.saturating_add(1)
        };
    }
}
impl Tried {
    fn make_room(&mut self, situation: &str) {
        if self.situations.len() >= MAX_SITUATIONS
            && !self.situations.contains_key(situation)
            && let Some(oldest) = self
                .situations
                .iter()
                .min_by_key(|(_, s)| s.last)
                .map(|(k, _)| k.clone())
        {
            self.situations.remove(&oldest);
        }
    }
    // Bounded recent history; permanent surprise bans live in the driver.
    pub fn refused(&self, situation: &str, action: &str, kind: &str, tick: u64) -> bool {
        let Some(s) = self.situations.get(situation) else {
            return false;
        };
        s.actions.get(action).is_some_and(|a| {
            tick.saturating_sub(a.last) < 3000 && a.failures >= if a.verified { 4 } else { 2 }
        }) || s
            .kinds
            .get(kind)
            .is_some_and(|a| tick.saturating_sub(a.last) < 3000 && !a.verified && a.failures >= 3)
            || (!s.actions.contains_key(action) && s.actions.len() >= MAX_ACTIONS)
            || (!s.kinds.contains_key(kind) && s.kinds.len() >= MAX_ACTIONS)
    }
    pub fn note(&mut self, situation: &str, action: &str, kind: &str, verified: bool, tick: u64) {
        self.make_room(situation);
        let s = self.situations.entry(situation.into()).or_default();
        s.last = tick;
        if s.actions.len() < MAX_ACTIONS || s.actions.contains_key(action) {
            s.actions
                .entry(action.into())
                .or_default()
                .note(verified, tick);
        }
        if s.kinds.len() < MAX_ACTIONS || s.kinds.contains_key(kind) {
            s.kinds.entry(kind.into()).or_default().note(verified, tick);
        }
    }
    pub fn ask(&mut self, situation: &str, tick: u64) -> bool {
        self.make_room(situation);
        let s = self.situations.entry(situation.into()).or_default();
        s.last = tick;
        s.asks.retain(|at| tick.saturating_sub(*at) < 600);
        if s.asks.len() == 6 {
            s.asks.remove(0);
        }
        s.asks.push(tick);
        s.asks.len() >= 6
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_and_asked_again_expire_at_reference_windows() {
        let mut t = Tried::default();
        t.note("s", "a", "k", false, 1);
        t.note("s", "a", "k", false, 2);
        assert!(t.refused("s", "a", "k", 3001));
        assert!(!t.refused("s", "a", "k", 3002));
        for n in 0..6 {
            assert_eq!(t.ask("s", n), n == 5);
        }
        assert!(!t.ask("s", 605));
    }
    #[test]
    fn exact_thresholds_and_success_reset() {
        for verified in [false, true] {
            let mut t = Tried::default();
            if verified {
                t.note("s", "a", "k", true, 0);
            }
            let limit = if verified { 4 } else { 2 };
            for n in 0..limit {
                assert!(!t.refused("s", "a", "k", n));
                t.note("s", "a", "k", false, n);
            }
            assert!(t.refused("s", "a", "k", 10));
            assert!(!t.refused("other", "a", "k", 10));
            t.note("s", "a", "k", true, 11);
            assert!(!t.refused("s", "a", "k", 11));
        }
    }
    #[test]
    fn kind_blocks_argument_tweaks_unless_ever_verified() {
        for verified in [false, true] {
            let mut t = Tried::default();
            if verified {
                t.note("s", "old", "k", true, 0);
            }
            for n in 0..3 {
                t.note("s", &n.to_string(), "k", false, n);
            }
            assert_eq!(t.refused("s", "new", "k", 4), !verified);
            assert!(!t.refused("s", "new", "other", 4));
        }
    }
    #[test]
    fn sixth_ask_counts_verified_steps_and_survives_reload() {
        let mut t = Tried::default();
        for n in 1..=6 {
            t.note("s", "a", "k", true, n);
            assert_eq!(t.ask("s", n), n >= 6);
            t = serde_json::from_slice(&serde_json::to_vec(&t).unwrap()).unwrap();
        }
        assert!(!t.ask("other", 7));
    }
}
