//! Deterministic integer/string/bool predicates over recorded observations.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Scalar {
    Integer(i64),
    String(String),
    Bool(bool),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reading {
    pub field: String,
    pub pointer: String,
}
impl Reading {
    pub fn validate(&self) -> Result<(), String> {
        if self.field.trim().is_empty()
            || (!self.pointer.is_empty() && !self.pointer.starts_with('/'))
            || self
                .pointer
                .split('~')
                .skip(1)
                .any(|s| !s.starts_with(['0', '1']))
        {
            return Err("invalid reading name/JSON Pointer".into());
        }
        Ok(())
    }
    pub fn read(&self, observation: &Value) -> Option<Scalar> {
        serde_json::from_value(observation.pointer(&self.pointer)?.clone()).ok()
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub episode: String,
    pub step: u64,
    pub pointer: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fact {
    pub reading: Reading,
    pub value: Scalar,
    pub provenance: Provenance,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Operator {
    Equals,
    AtLeast,
    AtMost,
    ChangeAtLeast,
    ChangeAtMost,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Predicate {
    pub reading: Reading,
    pub op: Operator,
    pub value: Scalar,
}
impl Predicate {
    pub fn validate(&self) -> Result<(), String> {
        self.reading.validate()?;
        if self.op != Operator::Equals && !matches!(self.value, Scalar::Integer(_)) {
            return Err("ordered/change predicates require integers".into());
        }
        Ok(())
    }
    pub fn evaluate(&self, start: &Value, end: &Value) -> Option<bool> {
        let actual = self.reading.read(end)?;
        match (&self.op, actual, &self.value) {
            (Operator::Equals, a, b) => Some(a == *b),
            (Operator::AtLeast, Scalar::Integer(a), Scalar::Integer(b)) => Some(a >= *b),
            (Operator::AtMost, Scalar::Integer(a), Scalar::Integer(b)) => Some(a <= *b),
            (
                Operator::ChangeAtLeast | Operator::ChangeAtMost,
                Scalar::Integer(a),
                Scalar::Integer(b),
            ) => {
                let Scalar::Integer(old) = self.reading.read(start)? else {
                    return None;
                };
                // Widen before subtraction; the full i64 difference fits i128.
                let delta = i128::from(a) - i128::from(old);
                Some(if self.op == Operator::ChangeAtLeast {
                    delta >= i128::from(*b)
                } else {
                    delta <= i128::from(*b)
                })
            }
            _ => None,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Start {
    TryStart,
    EveryStep,
    WhenBecomesTrue,
    EventChanged(Reading),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub id: String,
    pub start: Start,
    pub when: Vec<Predicate>,
    pub expect: Vec<Predicate>,
    /// Compare the starting observation with the endpoint N consecutive steps later.
    pub within_steps: u32,
    pub unless_changed: Vec<Reading>,
}
impl Rule {
    pub fn validate(&self) -> Result<(), String> {
        if self.id.trim().is_empty()
            || self.expect.is_empty()
            || self.within_steps == 0
            || self.within_steps > 10_000
            || (self.start == Start::WhenBecomesTrue && self.when.is_empty())
        {
            return Err("invalid rule id, expectation or horizon".into());
        }
        for predicate in self.when.iter().chain(&self.expect) {
            predicate.validate()?;
        }
        if self
            .when
            .iter()
            .any(|p| matches!(p.op, Operator::ChangeAtLeast | Operator::ChangeAtMost))
        {
            return Err("start conditions cannot compare future changes".into());
        }
        for reading in &self.unless_changed {
            reading.validate()?;
        }
        if let Start::EventChanged(reading) = &self.start {
            reading.validate()?;
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Statement {
    Reading(Reading),
    Fact(Fact),
    Rule(Rule),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraceStep {
    /// Stable source run/episode identity, not a producer-reused step counter.
    pub episode: String,
    pub step: u64,
    pub policy_version: String,
    pub observation: Value,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleScore {
    pub id: String,
    pub passed: u64,
    pub failed: u64,
    pub not_triggered: u64,
    pub inconclusive: u64,
    pub pending: u64,
    pub failed_steps: Vec<u64>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatementScorecard {
    pub rules: Vec<RuleScore>,
    pub errors: Vec<String>,
}
impl StatementScorecard {
    pub fn passed(&self) -> bool {
        self.errors.is_empty()
            && !self.rules.is_empty()
            && self
                .rules
                .iter()
                .all(|r| r.passed > 0 && r.failed == 0 && r.inconclusive == 0 && r.pending == 0)
    }
}
pub fn validate_trace(trace: &[TraceStep]) -> Result<(), String> {
    for (i, step) in trace.iter().enumerate() {
        coglet_runtime::cbor(&step.observation)?; // rejects floats/profile violations
        if step.episode.is_empty()
            || step.policy_version.is_empty()
            || (i > 0
                && (trace[i - 1].step.checked_add(1) != Some(step.step)
                    || trace[i - 1].policy_version != step.policy_version
                    || trace[i - 1].episode != step.episode))
        {
            return Err("trace gap, ordering or policy version change".into());
        }
    }
    Ok(())
}
fn conditions(predicates: &[Predicate], observation: &Value) -> Option<bool> {
    let values: Option<Vec<bool>> = predicates
        .iter()
        .map(|p| p.evaluate(observation, observation))
        .collect();
    values.map(|v| v.into_iter().all(|b| b))
}
/// No providers, runtime mutation or wall clocks. Missing evidence never passes.
pub fn score_statements(rules: &[Rule], trace: &[TraceStep]) -> StatementScorecard {
    let mut card = StatementScorecard::default();
    if let Err(e) = validate_trace(trace) {
        card.errors.push(e);
        return card;
    }
    let mut ids = BTreeSet::new();
    for rule in rules {
        if let Err(e) = rule.validate() {
            card.errors.push(e);
            continue;
        }
        if !ids.insert(&rule.id) {
            card.errors.push("duplicate rule id".into());
            continue;
        }
        let mut score = RuleScore {
            id: rule.id.clone(),
            ..Default::default()
        };
        let mut seen_events = BTreeSet::new();
        for (i, start) in trace.iter().enumerate() {
            let when = conditions(&rule.when, &start.observation);
            let trigger = match &rule.start {
                Start::TryStart => Some(i == 0),
                Start::EveryStep => Some(true),
                Start::WhenBecomesTrue => {
                    if i == 0 {
                        Some(false)
                    } else {
                        conditions(&rule.when, &trace[i - 1].observation)
                            .zip(when)
                            .map(|(old, new)| !old && new)
                    }
                }
                Start::EventChanged(reading) => reading.read(&start.observation).map(|value| {
                    seen_events.insert(serde_json::to_string(&value).expect("scalar serializes"))
                }),
            };
            if trigger == Some(false) || when == Some(false) {
                score.not_triggered += 1;
                continue;
            }
            if trigger.is_none() || when.is_none() {
                score.inconclusive += 1;
                continue;
            }
            let end_index = i + rule.within_steps as usize;
            let window = &trace[i..=end_index.min(trace.len() - 1)];
            if rule.unless_changed.iter().any(|r| {
                let initial = r.read(&start.observation);
                initial.is_none() || window.iter().any(|s| r.read(&s.observation) != initial)
            }) {
                score.inconclusive += 1;
                continue;
            }
            let Some(end) = trace.get(end_index) else {
                score.pending += 1;
                continue;
            };
            let results: Option<Vec<bool>> = rule
                .expect
                .iter()
                .map(|p| p.evaluate(&start.observation, &end.observation))
                .collect();
            match results {
                None => score.inconclusive += 1,
                Some(v) if v.iter().all(|b| *b) => score.passed += 1,
                Some(_) => {
                    score.failed += 1;
                    score.failed_steps.push(end.step);
                }
            }
        }
        card.rules.push(score);
    }
    card
}
