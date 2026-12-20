//! Precommitted predictions and restart-safe, consecutive live-try progress.
use crate::gate::statements::{
    Rule, Start, StatementScorecard, TraceStep, score_statements, validate_trace,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TryPrediction {
    pub policy_version: String,
    pub expect: Vec<Rule>,
    pub within_steps: u32,
    /// Inclusive maximum failed-check rate, in thousandths. 1000 is refused:
    /// a prediction must rule out at least one possible failure rate.
    pub max_surprise_rate: u16,
}
impl TryPrediction {
    pub fn validate(&self) -> Result<(), String> {
        if self.policy_version.trim().is_empty()
            || self.policy_version.len() > 128
            || self.expect.is_empty()
            || self.expect.len() > 128
            || self.within_steps == 0
            || self.within_steps > 10_000
            || self.max_surprise_rate >= 1000
        {
            return Err("invalid prediction identity, rules, horizon or per-mille rate".into());
        }
        let mut ids = std::collections::BTreeSet::new();
        for rule in &self.expect {
            rule.validate()?;
            if rule.within_steps > self.within_steps || !ids.insert(&rule.id) {
                return Err("rule horizon exceeds try or duplicate rule id".into());
            }
            // An every-step rule always leaves an unclosed trailing window.
            // Live tries must declare bounded, once-only expectations.
            if rule.start != Start::TryStart || !rule.when.is_empty() {
                return Err("live try rules must start unconditionally at TryStart".into());
            }
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollbackRecommendation {
    pub policy_version: String,
    pub scorecard: StatementScorecard,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TryResult {
    Passed(StatementScorecard),
    Failed(RollbackRecommendation),
    Inconclusive {
        reason: String,
        scorecard: StatementScorecard,
    },
}
/// Scores only the precommitted window, never moves its start or reads later data.
/// Incomplete/gapped/version-switched observations cannot establish success.
pub fn score_live_try(prediction: &TryPrediction, trace: &[TraceStep]) -> TryResult {
    let inconclusive = |reason: String, scorecard| TryResult::Inconclusive { reason, scorecard };
    if let Err(e) = prediction.validate() {
        return inconclusive(e, StatementScorecard::default());
    }
    let trace = &trace[..trace.len().min(prediction.within_steps as usize + 1)];
    if let Err(e) = validate_trace(trace) {
        return inconclusive(e, StatementScorecard::default());
    }
    if trace.is_empty()
        || trace
            .iter()
            .any(|s| s.policy_version != prediction.policy_version)
    {
        return inconclusive(
            "missing starting observation or wrong policy".into(),
            StatementScorecard::default(),
        );
    }
    let card = score_statements(&prediction.expect, trace);
    if trace.len() <= prediction.within_steps as usize {
        return inconclusive("try window is incomplete".into(), card);
    }
    if !card.errors.is_empty()
        || card
            .rules
            .iter()
            .any(|r| r.inconclusive > 0 || r.pending > 0 || r.passed + r.failed == 0)
    {
        return inconclusive("missing or interrupted evidence".into(), card);
    }
    let passed: u128 = card.rules.iter().map(|r| u128::from(r.passed)).sum();
    let failed: u128 = card.rules.iter().map(|r| u128::from(r.failed)).sum();
    if failed * 1000 > (passed + failed) * u128::from(prediction.max_surprise_rate) {
        TryResult::Failed(RollbackRecommendation {
            policy_version: prediction.policy_version.clone(),
            scorecard: card,
        })
    } else {
        TryResult::Passed(card)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiveTry {
    prediction: TryPrediction,
    trace: Vec<TraceStep>,
    result: TryResult,
}
impl LiveTry {
    pub fn prediction(&self) -> &TryPrediction {
        &self.prediction
    }
    pub fn trace(&self) -> &[TraceStep] {
        &self.trace
    }
    pub fn result(&self) -> &TryResult {
        &self.result
    }
}
/// Supervisor-owned private path only. No runtime/network/provider references.
/// One immediate transaction binds immutable prediction, starting observation,
/// progress and terminal recommendation. Callers deliver Failed recommendations;
/// this crate never installs or rolls back live policy itself.
pub struct LiveTryStore {
    db: Connection,
}
impl LiveTryStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        let db = Connection::open(path).map_err(|e| e.to_string())?;
        crate::gate::sqlite::busy_timeout(&db, std::time::Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        crate::gate::sqlite::wal_full(&db).map_err(|e| e.to_string())?;
        db.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS live_tries(id TEXT PRIMARY KEY, body TEXT NOT NULL);",
        )
        .map_err(|e| e.to_string())?;
        Ok(Self { db })
    }
    pub fn begin(
        &mut self,
        id: &str,
        prediction: TryPrediction,
        initial: TraceStep,
    ) -> Result<LiveTry, String> {
        prediction.validate()?;
        validate_trace(std::slice::from_ref(&initial))?;
        if id.is_empty() || id.len() > 128 || initial.policy_version != prediction.policy_version {
            return Err("invalid try identity or initial policy".into());
        }
        let trace = vec![initial];
        let live = LiveTry {
            result: score_live_try(&prediction, &trace),
            prediction,
            trace,
        };
        let body = serde_json::to_string(&live).map_err(|e| e.to_string())?;
        self.db
            .execute("INSERT INTO live_tries VALUES(?1,?2)", params![id, body])
            .map_err(|e| e.to_string())?;
        Ok(live)
    }
    pub fn load(&self, id: &str) -> Result<Option<LiveTry>, String> {
        let body: Option<String> = self
            .db
            .query_row("SELECT body FROM live_tries WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .optional()
            .map_err(|e| e.to_string())?;
        body.map(|b| serde_json::from_str(&b).map_err(|e| e.to_string()))
            .transpose()
    }
    pub fn append(&mut self, id: &str, step: TraceStep) -> Result<LiveTry, String> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        let body: String = tx
            .query_row("SELECT body FROM live_tries WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .map_err(|e| e.to_string())?;
        let mut live: LiveTry = serde_json::from_str(&body).map_err(|e| e.to_string())?;
        // Identical retries recover progress; conflicting/reordered steps cannot rewrite it.
        if let Some(old) = live.trace.iter().find(|s| s.step == step.step) {
            return if old == &step {
                Ok(live)
            } else {
                Err("conflicting observation retry".into())
            };
        }
        if live.trace.len() > live.prediction.within_steps as usize {
            return Err("try already complete".into());
        }
        let previous = live.trace.last().ok_or("missing stored start")?;
        if previous.step.checked_add(1) != Some(step.step)
            || step.policy_version != live.prediction.policy_version
            || step.episode != previous.episode
        {
            return Err("live try gap or policy change; interrupt rather than shift window".into());
        }
        validate_trace(std::slice::from_ref(&step))?;
        live.trace.push(step);
        live.result = score_live_try(&live.prediction, &live.trace);
        tx.execute(
            "UPDATE live_tries SET body=?2 WHERE id=?1",
            params![id, serde_json::to_string(&live).map_err(|e| e.to_string())?],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(live)
    }
}
