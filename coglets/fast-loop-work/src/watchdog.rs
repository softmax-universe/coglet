//! Receipt-backed, goal-local rolling watchdog. Logical time is injected by runtime.
#[cfg(test)]
mod reliability_tests {
    use super::*;
    use coglet_fast_loop::policy::ExpectedResult;
    use serde_json::json;
    fn changed(p: &str) -> ExpectedResult {
        ExpectedResult::Changed { pointer: p.into() }
    }
    #[test]
    fn sixty_verified_toggles_are_undone_but_monotonic_and_stationary_are_not() {
        for mode in 0..3 {
            let mut w = Watchdog::default();
            for n in 0..60 {
                let x = match mode {
                    0 => n % 2,
                    1 => n,
                    _ => 0,
                };
                let y = match mode {
                    0 => (n + 1) % 2,
                    1 => n + 1,
                    _ => 0,
                };
                let alarm = w.transition("move", &changed("/x"), &json!({"x":x}), &json!({"x":y}));
                assert_eq!(alarm, mode == 0 && n == 59);
                w.observe(
                    Sample {
                        at: n as u64,
                        done: n as u64,
                        skill: "move".into(),
                        version: 1,
                    },
                    100,
                    1000,
                );
            }
            assert_eq!(w.undone, mode == 0);
        }
    }
    #[test]
    fn incidental_motion_and_incompatible_targets_do_not_make_a_trajectory() {
        let mut w = Watchdog::default();
        for n in 0..100 {
            assert!(!w.transition(
                "wait",
                &changed("/missing"),
                &json!({"clock":n}),
                &json!({"clock":n+1})
            ));
        }
        assert!(w.aimed.is_empty());
        for n in 0..60 {
            assert!(!w.transition(
                "move",
                &changed(if n % 2 == 0 { "/x" } else { "/y" }),
                &json!({"x":0,"y":1}),
                &json!({"x":1,"y":0})
            ));
        }
        assert!(!w.undone);
        // More than 60 observations of each target must not be stitched across
        // intervening incompatible targets (including restored old history).
        for n in 0..240 {
            let x = (n / 2) % 2;
            assert!(!w.transition(
                "move",
                &changed(if n % 2 == 0 { "/x" } else { "/y" }),
                &json!({"x":x,"y":x}),
                &json!({"x":1-x,"y":1-x}),
            ));
        }
        assert!(!w.undone);
    }
    #[test]
    fn led_to_counts_only_other_commands_and_flags_exactly_half_after_twenty() {
        for hits in [9, 10, 20] {
            let mut w = Watchdog::default();
            w.transition(
                "merchant",
                &changed("/tick"),
                &json!({"tick":0}),
                &json!({"tick":1}),
            );
            for n in 0..20 {
                w.transition(
                    "fight",
                    &changed("/damage"),
                    &json!({"tick":0,"damage":n}),
                    &json!({"tick":i32::from(n<hits),"damage":n+1}),
                );
            }
            assert_eq!(w.tautologies.contains(&"merchant".into()), hits >= 10);
            assert!(!w.tautologies.contains(&"fight".into()));
            let row = &w.led_to["merchant"];
            assert_eq!(row.elsewhere, 20);
            assert_eq!(row.met_elsewhere, hits as u64);
            let restored: Watchdog =
                serde_json::from_slice(&serde_json::to_vec(&w).unwrap()).unwrap();
            assert_eq!(restored.tautologies, w.tautologies);
        }
    }
    #[test]
    fn targeted_vectors_and_large_integer_small_deltas_use_euclidean_distance() {
        for origin in [0, i64::MAX - 10] {
            let mut w = Watchdog::default();
            for n in 0..60 {
                let x = origin + n % 2;
                let next = origin + (n + 1) % 2;
                w.transition(
                    "move",
                    &changed("/position"),
                    &json!({"position":[x,0]}),
                    &json!({"position":[next,0]}),
                );
            }
            assert!(w.undone);
            assert_eq!(w.aimed.last().unwrap().len(), 2);
        }
    }
    #[test]
    fn changing_prediction_resets_comparison_not_old_denominator() {
        let mut w = Watchdog::default();
        w.transition(
            "a",
            &changed("/tick"),
            &json!({"tick":0}),
            &json!({"tick":1}),
        );
        for _ in 0..20 {
            w.transition("b", &changed("/x"), &json!({"tick":0}), &json!({"tick":1}));
        }
        assert!(w.tautologies.contains(&"a".into()));
        w.transition("a", &changed("/x"), &json!({}), &json!({}));
        assert!(w.tautologies.is_empty());
    }
}

use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Sample {
    pub at: u64,
    pub done: u64,
    pub skill: String,
    pub version: u64,
}
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct Watchdog {
    pub samples: Vec<Sample>,
    pub strikes: u8,
    pub audited: bool,
    /// Targeted values are independent of aggregate done counters: a verified
    /// step can still undo the previous verified step.
    #[serde(default)]
    pub aimed: Vec<std::collections::BTreeMap<String, i64>>,
    #[serde(default)]
    pub led_to: std::collections::BTreeMap<String, Command>,
    #[serde(default)]
    pub undone: bool,
    #[serde(default)]
    pub tautologies: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Command {
    expected: coglet_fast_loop::policy::ExpectedResult,
    elsewhere: u64,
    met_elsewhere: u64,
}
impl Watchdog {
    /// Called only for a receipt/cursor-validated transition. No model output
    /// or incidental counters can supply the coordinates being tracked.
    pub fn transition(
        &mut self,
        command: &str,
        expected: &coglet_fast_loop::policy::ExpectedResult,
        before: &serde_json::Value,
        after: &serde_json::Value,
    ) -> bool {
        use coglet_fast_loop::policy::ExpectedResult;
        for (name, row) in &mut self.led_to {
            if name != command {
                row.elsewhere = row.elsewhere.saturating_add(1);
                row.met_elsewhere = row
                    .met_elsewhere
                    .saturating_add(u64::from(row.expected.verify(before, after)));
            }
        }
        if self.led_to.len() < 32 || self.led_to.contains_key(command) {
            let row = self
                .led_to
                .entry(command.into())
                .or_insert_with(|| Command {
                    expected: expected.clone(),
                    elsewhere: 0,
                    met_elsewhere: 0,
                });
            if row.expected != *expected {
                // Never attribute old comparisons to a new prediction.
                *row = Command {
                    expected: expected.clone(),
                    elsewhere: 0,
                    met_elsewhere: 0,
                };
            }
        }
        self.tautologies = self
            .led_to
            .iter()
            .filter(|(_, row)| {
                row.elsewhere >= 20 && row.met_elsewhere >= row.elsewhere.div_ceil(2)
            })
            .map(|(name, _)| name.clone())
            .collect();
        let pointer = match expected {
            ExpectedResult::Changed { pointer } | ExpectedResult::Equals { pointer, .. } => {
                Some(pointer)
            }
            _ => None,
        };
        let mut point = std::collections::BTreeMap::new();
        if let Some(pointer) = pointer {
            fn numbers(
                path: &str,
                before: &serde_json::Value,
                after: &serde_json::Value,
                point: &mut std::collections::BTreeMap<String, i64>,
                depth: usize,
            ) {
                if depth > 8 || point.len() >= 12 {
                    return;
                }
                let number =
                    |v: &serde_json::Value| v.as_i64().or_else(|| v.as_bool().map(i64::from));
                if number(before).is_some()
                    && let Some(value) = number(after)
                {
                    point.insert(path.into(), value);
                } else if let Some(values) = after.as_array() {
                    for (i, value) in values.iter().enumerate().take(12) {
                        if let Some(old) = before.get(i) {
                            numbers(&format!("{path}/{i}"), old, value, point, depth + 1);
                        }
                    }
                } else if let Some(values) = after.as_object() {
                    for (key, value) in values.iter().take(12) {
                        if let Some(old) = before.get(key) {
                            let key = key.replace('~', "~0").replace('/', "~1");
                            numbers(&format!("{path}/{key}"), old, value, point, depth + 1);
                        }
                    }
                }
            }
            if let (Some(before), Some(after)) = (before.pointer(pointer), after.pointer(pointer)) {
                numbers(pointer, before, after, &mut point, 0);
            }
        }
        // Keep only targeted transitions. Incompatible target sets cannot form
        // a trajectory; retain a bounded 600-step search window as in Loopy.
        if !point.is_empty() {
            if self
                .aimed
                .last()
                .is_some_and(|last| !last.keys().eq(point.keys()))
            {
                // Never splice unrelated target runs into a synthetic path.
                self.aimed.clear();
            }
            self.aimed.push(point);
            if self.aimed.len() > 600 {
                self.aimed.remove(0);
            }
            self.undone = self.is_undone();
        }
        !self.audited && (self.undone || !self.tautologies.is_empty())
    }
    fn is_undone(&self) -> bool {
        let Some(last) = self.aimed.last() else {
            return false;
        };
        let points: Vec<Vec<i64>> = self
            .aimed
            .iter()
            .rev()
            .take_while(|point| point.keys().eq(last.keys()))
            .take(60)
            .map(|point| point.values().copied().collect())
            .collect();
        if points.len() < 60 {
            return false;
        }
        let points = &points[points.len() - 60..];
        let distance = |a: &[i64], b: &[i64]| {
            a.iter()
                .zip(b)
                .map(|(a, b)| {
                    let delta = (i128::from(*a) - i128::from(*b)) as f64;
                    delta * delta
                })
                .sum::<f64>()
                .sqrt()
        };
        let moved: f64 = points.windows(2).map(|p| distance(&p[0], &p[1])).sum();
        let got = distance(&points[0], &points[59]);
        moved > 0.0 && moved >= 10.0 * got
    }

    pub fn observe(&mut self, sample: Sample, steps: usize, window_us: u64) -> bool {
        if self
            .samples
            .last()
            .is_some_and(|last| sample.done > last.done)
        {
            self.samples.clear();
            self.strikes = 0;
        }
        if self.samples.len() > steps {
            self.samples.remove(0);
        }
        self.samples.push(sample);
        self.stalled(self.samples.last().unwrap().at, steps, window_us)
    }
    pub fn stalled(&self, now: u64, steps: usize, window_us: u64) -> bool {
        if self.audited {
            return false;
        }
        if self.strikes >= 3 {
            return true;
        }
        let Some(first) = self.samples.first() else {
            return false;
        };
        let last = self.samples.last().unwrap();
        self.samples.len() >= 2
            && last.done <= first.done
            && (self.samples.len() > steps || now.saturating_sub(first.at) >= window_us)
    }
}

pub const TURN_TIMEOUT_US: u64 = 60_000_000;

/// Local planner context only. Rotation never changes the mission, lease,
/// replay ledger, or the IDs of requests already staged with the gateway.
#[derive(Default, Deserialize, Serialize)]
pub struct SlowSession {
    pub epoch: u64,
    timeouts: u8,
    continuation: Option<(String, String)>,
}

impl SlowSession {
    pub fn finish_turn(&mut self, timed_out: bool) {
        if !timed_out {
            self.timeouts = 0;
        } else {
            self.timeouts = self.timeouts.saturating_add(1);
            if self.timeouts >= 3 {
                self.epoch = self.epoch.saturating_add(1);
                self.clear();
            }
        }
    }

    pub fn clear(&mut self) {
        self.continuation = None;
        self.timeouts = 0;
    }

    pub fn remember(&mut self, mission: String, plan: &str) {
        self.continuation = Some((mission, plan.to_owned()));
    }

    pub fn context(&self, mission: &str) -> Option<&str> {
        self.continuation
            .as_ref()
            .filter(|(id, _)| id == mission)
            .map(|(_, plan)| plan.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completed_or_cancelled_turns_break_the_timeout_streak() {
        let mut session = SlowSession::default();
        session.remember("goal".into(), "plan");
        session.finish_turn(true);
        session.finish_turn(true);
        session.finish_turn(false);
        session.finish_turn(true);
        assert_eq!(session.epoch, 0);
        assert_eq!(session.context("goal"), Some("plan"));
        session.clear();
        session.finish_turn(true);
        session.finish_turn(true);
        assert_eq!(session.epoch, 0);
        session.finish_turn(true);
        assert_eq!(session.epoch, 1);
        assert_eq!(session.context("goal"), None);
    }
}
