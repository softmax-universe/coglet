//! Opt-in deterministic early-exit gate for the second-pass `llm.complete`.
//!
//! A caller that refines a first-pass `decide` record with a second provider call
//! may ask this gate whether the first pass is already unambiguous. The decision
//! is a pure function of the request, the first-pass record and the policy: no
//! wall clock, randomness, provider I/O or wire/ABI field. Refusal, failure,
//! invalid, inconsistent, low-confidence or low-margin first passes always run
//! the second pass. A skip never reserves `TaskScope` budget; a run reserves it
//! at the final boundary exactly like any other outbound call. Every decision
//! is recorded in a canonical [`Trace`] with its reason and the saved units, and
//! [`Trace::replay`] re-derives each decision from the same inputs.
//!
//! Host-local scheduling aid, not a grant, provider-disclosure authorization or
//! spend ledger. Saved units are the caller-declared upper bound of the skipped
//! call, not measured provider usage.
use crate::decide::{self, Answer, DecideAsk, DecideResult, Probability, Question};
use coglet_types::task_scope::{TaskScope, TaskScopeError};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Capability charged against the `TaskScope` for a second pass that runs.
pub const CAPABILITY: &str = "llm.complete";
const TRACE_VERSION: u64 = 1;
const MAX_ENTRIES: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Decide(decide::Error),
    Scope(TaskScopeError),
    Policy,
    Trace,
    /// Replay derived a different decision than the one recorded.
    Mismatch,
}
pub type Result<T> = std::result::Result<T, Error>;
impl From<decide::Error> for Error {
    fn from(e: decide::Error) -> Self {
        Self::Decide(e)
    }
}

/// Thresholds in fixed-point millionths; a gate without a policy never skips.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    /// Minimum backend confidence and chosen-label (or certainty) probability.
    pub min_confidence: Probability,
    /// Minimum gap between the two most probable labels of choice/score answers.
    pub min_margin: Probability,
}
impl Policy {
    /// Thresholds must be positive: zero would let any record skip.
    pub fn new(min_confidence: Probability, min_margin: Probability) -> Result<Self> {
        if min_confidence.millionths() == 0 || min_margin.millionths() == 0 {
            return Err(Error::Policy);
        }
        Ok(Self {
            min_confidence,
            min_margin,
        })
    }
}

/// What the caller observed from the first provider pass.
#[derive(Clone, Copy, Debug)]
pub enum FirstPass<'a> {
    Answered(&'a DecideResult),
    /// The provider declined; always runs the second pass.
    Refused,
    /// Transport/provider failure with no usable record.
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Unambiguous,
    Disabled,
    Refused,
    Failed,
    Invalid,
    Empty,
    LowConfidence,
    LowMargin,
    Inconsistent,
}
impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unambiguous => "unambiguous",
            Self::Disabled => "disabled",
            Self::Refused => "refused",
            Self::Failed => "failed",
            Self::Invalid => "invalid",
            Self::Empty => "empty",
            Self::LowConfidence => "low_confidence",
            Self::LowMargin => "low_margin",
            Self::Inconsistent => "inconsistent",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        [
            Self::Unambiguous,
            Self::Disabled,
            Self::Refused,
            Self::Failed,
            Self::Invalid,
            Self::Empty,
            Self::LowConfidence,
            Self::LowMargin,
            Self::Inconsistent,
        ]
        .into_iter()
        .find(|r| r.as_str() == s)
    }
}

/// Units the skipped second pass would have reserved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Saved {
    pub calls: u64,
    pub tokens: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Skip,
    Run,
}

/// Result of the pure consistency check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub decision: Decision,
    pub reason: Reason,
    /// First question (in name order) that blocked a skip, when attributable.
    pub question: Option<String>,
}

fn verdict(decision: Decision, reason: Reason, question: Option<&str>) -> Verdict {
    Verdict {
        decision,
        reason,
        question: question.map(str::to_owned),
    }
}
fn run(reason: Reason, question: Option<&str>) -> Verdict {
    verdict(Decision::Run, reason, question)
}

/// Two largest probabilities in millionths (equal on a tie, so margin is zero).
fn top_two(p: &BTreeMap<String, Probability>) -> (u32, u32) {
    let mut v: Vec<u32> = p.values().map(|p| p.millionths()).collect();
    v.sort_unstable_by(|a, b| b.cmp(a));
    (
        v.first().copied().unwrap_or(0),
        v.get(1).copied().unwrap_or(0),
    )
}

/// Deterministic first-pass consistency check. `policy == None` is the default
/// opt-out and always runs the second pass.
pub fn evaluate(policy: Option<&Policy>, request: &DecideAsk, first: FirstPass<'_>) -> Verdict {
    let Some(policy) = policy else {
        return run(Reason::Disabled, None);
    };
    let result = match first {
        FirstPass::Refused => return run(Reason::Refused, None),
        FirstPass::Failed => return run(Reason::Failed, None),
        FirstPass::Answered(r) => r,
    };
    if result.answers.is_empty() {
        return run(Reason::Empty, None);
    }
    if result.validate(request).is_err() {
        return run(Reason::Invalid, None);
    }
    let (min_conf, min_margin) = (
        policy.min_confidence.millionths(),
        policy.min_margin.millionths(),
    );
    // BTreeMap order makes the attributed question deterministic.
    for (name, answer) in &result.answers {
        let q = Some(name.as_str());
        // (chosen label probability, distribution, backend confidence)
        let labelled = match answer {
            Answer::Choice {
                choice,
                probabilities,
                confidence,
            } => Some((
                probabilities.get(choice).map(|p| p.millionths()),
                probabilities,
                confidence.millionths(),
            )),
            Answer::Score {
                score,
                probabilities,
                confidence,
            } => {
                // Validated: score indexes a level of the matching question.
                let label = match request.questions.get(name) {
                    Some(Question::Score { levels, .. }) => levels.get(usize::from(*score)),
                    _ => None,
                };
                Some((
                    label
                        .and_then(|l| probabilities.get(l))
                        .map(|p| p.millionths()),
                    probabilities,
                    confidence.millionths(),
                ))
            }
            Answer::Noul { .. } => None,
        };
        let Some((chosen, probabilities, confidence)) = labelled else {
            if answer.confidence().millionths() < min_conf {
                return run(Reason::LowConfidence, q);
            }
            continue;
        };
        let (top, second) = top_two(probabilities);
        // The reported answer must be a maximum of its own distribution.
        if chosen != Some(top) {
            return run(Reason::Inconsistent, q);
        }
        if top - second < min_margin {
            return run(Reason::LowMargin, q);
        }
        if confidence.min(top) < min_conf {
            return run(Reason::LowConfidence, q);
        }
    }
    verdict(Decision::Skip, Reason::Unambiguous, None)
}

/// One recorded gate decision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub decision: Decision,
    pub reason: Reason,
    pub question: Option<String>,
    /// Non-zero only for skips.
    pub saved: Saved,
}

/// Ordered, bounded, canonical decision log.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trace {
    entries: Vec<Entry>,
}
impl Trace {
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }
    /// Total units saved by skips, saturating (never wraps).
    pub fn saved(&self) -> Saved {
        self.entries.iter().fold(Saved::default(), |a, e| Saved {
            calls: a.calls.saturating_add(e.saved.calls),
            tokens: a.tokens.saturating_add(e.saved.tokens),
        })
    }
    fn push(&mut self, e: Entry) -> Result<()> {
        if self.entries.len() >= MAX_ENTRIES {
            return Err(Error::Trace);
        }
        self.entries.push(e);
        Ok(())
    }
    /// Canonical compact bytes (sorted keys); identical inputs give identical bytes.
    pub fn to_json(&self) -> Vec<u8> {
        let entries: Vec<Value> = self
            .entries
            .iter()
            .map(|e| {
                json!({
                    "id": e.id,
                    "decision": match e.decision { Decision::Skip => "skip", Decision::Run => "run" },
                    "reason": e.reason.as_str(),
                    "question": e.question,
                    "saved": {"calls": e.saved.calls, "tokens": e.saved.tokens},
                })
            })
            .collect();
        serde_json::to_vec(&json!({"version": TRACE_VERSION, "entries": entries}))
            .unwrap_or_default()
    }
    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        let v: Value = serde_json::from_slice(bytes).map_err(|_| Error::Trace)?;
        if v["version"] != TRACE_VERSION {
            return Err(Error::Trace);
        }
        let mut trace = Self::default();
        for e in v["entries"].as_array().ok_or(Error::Trace)? {
            let decision = match e["decision"].as_str() {
                Some("skip") => Decision::Skip,
                Some("run") => Decision::Run,
                _ => return Err(Error::Trace),
            };
            let entry = Entry {
                id: e["id"].as_str().ok_or(Error::Trace)?.to_owned(),
                decision,
                reason: Reason::parse(e["reason"].as_str().ok_or(Error::Trace)?)
                    .ok_or(Error::Trace)?,
                question: match &e["question"] {
                    Value::Null => None,
                    Value::String(s) => Some(s.clone()),
                    _ => return Err(Error::Trace),
                },
                saved: Saved {
                    calls: e["saved"]["calls"].as_u64().ok_or(Error::Trace)?,
                    tokens: e["saved"]["tokens"].as_u64().ok_or(Error::Trace)?,
                },
            };
            trace.push(entry)?;
        }
        Ok(trace)
    }
    /// Re-derive entry `index` from the recorded first-pass inputs. Fails closed
    /// with `Mismatch` if the policy, record or declared second-pass tokens differ.
    pub fn replay(
        &self,
        index: usize,
        policy: Option<&Policy>,
        request: &DecideAsk,
        first: FirstPass<'_>,
        second_pass_tokens: u64,
    ) -> Result<()> {
        let e = self.entries.get(index).ok_or(Error::Trace)?;
        let v = evaluate(policy, request, first);
        let saved = saved_for(v.decision, second_pass_tokens);
        if e.id == request.id
            && e.decision == v.decision
            && e.reason == v.reason
            && e.question == v.question
            && e.saved == saved
        {
            Ok(())
        } else {
            Err(Error::Mismatch)
        }
    }
}

fn saved_for(decision: Decision, tokens: u64) -> Saved {
    match decision {
        Decision::Skip => Saved { calls: 1, tokens },
        Decision::Run => Saved::default(),
    }
}

/// Outcome of [`Gate::resolve`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    pub result: DecideResult,
    /// True when the second pass was skipped and `result` is the first pass.
    pub skipped: bool,
}

/// Policy plus the decision trace. Cheap to construct; one per caller.
#[derive(Clone, Debug, Default)]
pub struct Gate {
    policy: Option<Policy>,
    trace: Trace,
}
impl Gate {
    /// Opt-out: every call runs the second pass (still traced).
    pub fn disabled() -> Self {
        Self::default()
    }
    pub fn new(policy: Policy) -> Self {
        Self {
            policy: Some(policy),
            trace: Trace::default(),
        }
    }
    pub fn trace(&self) -> &Trace {
        &self.trace
    }
    pub fn policy(&self) -> Option<&Policy> {
        self.policy.as_ref()
    }

    /// Decide, record, and either return the first pass or run `second`.
    ///
    /// `second_pass_tokens` is the caller's upper bound for the second call
    /// (including output). On skip nothing is reserved on `scope` and the trace
    /// records one saved call plus those tokens. On run, `scope` (if any) must
    /// admit `CAPABILITY` first; a refusal returns `Scope` without invoking
    /// `second`. The trace entry is recorded before the second pass is invoked,
    /// so a failing second pass still leaves its (run) decision on record.
    /// The second result is validated against `request` before being returned.
    pub fn resolve(
        &mut self,
        request: &DecideAsk,
        first: FirstPass<'_>,
        second_pass_tokens: u64,
        scope: Option<&TaskScope>,
        second: impl FnOnce() -> decide::Result<DecideResult>,
    ) -> Result<Resolved> {
        request.validate()?;
        let v = evaluate(self.policy.as_ref(), request, first);
        self.trace.push(Entry {
            id: request.id.clone(),
            decision: v.decision,
            reason: v.reason,
            question: v.question,
            saved: saved_for(v.decision, second_pass_tokens),
        })?;
        if let (Decision::Skip, FirstPass::Answered(r)) = (v.decision, first) {
            return Ok(Resolved {
                result: r.clone(),
                skipped: true,
            });
        }
        if let Some(scope) = scope {
            scope
                .admit_outbound(CAPABILITY, second_pass_tokens)
                .map_err(Error::Scope)?;
        }
        let result = second()?;
        result.validate(request)?;
        Ok(Resolved {
            result,
            skipped: false,
        })
    }
}
