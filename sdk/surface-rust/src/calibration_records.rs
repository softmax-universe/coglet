//! Bounded caller-owned offline calibration records for Choice and Score.
//!
//! Inputs must already be authorized and correlated by the caller. This helper
//! preserves source-reported confidence, never infers a label, trains a model,
//! performs I/O, or grants authority. Scope/question/version are exact UTF-8
//! identities. Change version whenever question semantics or menus change.
//! Export is explicit and requires every decision to have an explicit outcome.
//! Import accepts only this module's canonical format; it is not authenticated:
//! it validates internal consistency, not the truth or origin of caller data.

use crate::decision::{AnswerError, ChoiceAnswer, LegalMenu, Probability, Route};
use crate::score::{Score, ScoreAnswer};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_RECORDS: usize = 8192;
pub const MAX_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_ID_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Identity,
    Duplicate,
    MissingDecision,
    Mismatch,
    Malformed,
    Limit,
    Incomplete,
}

/// Identity of one question's semantics in one caller-owned scope. No Unicode
/// normalization, trimming, version inference, or cross-scope joins occur.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub scope: String,
    pub question: String,
    pub version: String,
}

/// Complete immutable local answer projection. Candidate payloads are excluded;
/// Choice labels retain the original menu order, Score labels the scale order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Answer {
    Choice {
        labels: Vec<String>,
        selected: String,
        probabilities: Vec<(String, u32)>,
        confidence: u32,
    },
    Score {
        labels: Vec<String>,
        selected: String,
        probabilities: Vec<(String, u32)>,
        confidence: u32,
    },
}

/// Caller-supplied observed label, not a correctness guess. Score labels use
/// the original ordered scale, not an inferred numeric score or argmax.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Label {
    Choice { label: String },
    Score { label: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Outcome {
    outcome_id: String,
    source: String,
    label: Label,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    decision_id: String,
    identity: Identity,
    /// Opaque caller provenance (e.g. journal entry/state reference), never read.
    source: String,
    answer: Answer,
    outcome: Option<Outcome>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    format: u32,
    scope: String,
    records: Vec<Record>,
}

/// No global storage. Failed operations leave the collector byte-for-byte
/// unchanged. IDs are unique across the collector; outcome IDs are unique too.
/// Capacity includes pending decisions. All retained and encoded bytes are bounded.
#[derive(Clone, Debug)]
pub struct Collector {
    scope: String,
    capacity: usize,
    records: BTreeMap<String, Record>,
}

fn identity_text(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_ID_BYTES
}

impl Collector {
    pub fn new(scope: &str, capacity: usize) -> Result<Self, Error> {
        if !identity_text(scope) {
            return Err(Error::Identity);
        }
        if capacity == 0 || capacity > MAX_RECORDS {
            return Err(Error::Limit);
        }
        Ok(Self {
            scope: scope.into(),
            capacity,
            records: BTreeMap::new(),
        })
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    fn check_identity(&self, identity: &Identity) -> Result<(), Error> {
        if !identity_text(&identity.scope)
            || !identity_text(&identity.question)
            || !identity_text(&identity.version)
        {
            return Err(Error::Identity);
        }
        if identity.scope != self.scope {
            return Err(Error::Mismatch);
        }
        Ok(())
    }

    fn preflight(&self, id: &str, identity: &Identity, source: &str) -> Result<(), Error> {
        self.check_identity(identity)?;
        if !identity_text(id) || !identity_text(source) {
            return Err(Error::Identity);
        }
        if self.records.contains_key(id) {
            return Err(Error::Duplicate);
        }
        if self.len() >= self.capacity {
            return Err(Error::Limit);
        }
        Ok(())
    }

    /// Uses the existing public ChoiceAnswer/LegalMenu validator at threshold
    /// zero. Ties, non-argmax selections and reported zero confidence survive.
    /// No candidate is cloned, executed, serialized, or retained.
    pub fn record_choice<T>(
        &mut self,
        decision_id: &str,
        identity: &Identity,
        source: &str,
        candidates: &[(&str, T)],
        answer: Result<ChoiceAnswer<'_>, AnswerError>,
    ) -> Result<(), Error> {
        self.preflight(decision_id, identity, source)?;
        let menu = LegalMenu::new(candidates).map_err(|_| Error::Malformed)?;
        if !matches!(
            menu.select(answer, Probability::new(0).unwrap()),
            Route::Ready(_)
        ) {
            return Err(Error::Malformed);
        }
        let answer = answer.map_err(|_| Error::Malformed)?;
        self.insert(Record {
            decision_id: decision_id.into(),
            identity: identity.clone(),
            source: source.into(),
            answer: Answer::Choice {
                labels: candidates
                    .iter()
                    .map(|(label, _)| (*label).into())
                    .collect(),
                selected: answer.choice.into(),
                probabilities: owned_distribution(answer.probabilities),
                confidence: answer.confidence,
            },
            outcome: None,
        })
    }

    /// Uses the existing Score type without changing its public identity.
    pub fn record_score(
        &mut self,
        decision_id: &str,
        identity: &Identity,
        source: &str,
        score: &Score<'_>,
        answer: Result<ScoreAnswer<'_>, AnswerError>,
    ) -> Result<(), Error> {
        self.preflight(decision_id, identity, source)?;
        if !matches!(
            score.select(answer, Probability::new(0).unwrap()),
            Route::Ready(_)
        ) {
            return Err(Error::Malformed);
        }
        let answer = answer.map_err(|_| Error::Malformed)?;
        self.insert(Record {
            decision_id: decision_id.into(),
            identity: identity.clone(),
            source: source.into(),
            answer: Answer::Score {
                labels: score.levels().iter().map(|label| (*label).into()).collect(),
                selected: answer.selected.into(),
                probabilities: owned_distribution(answer.distribution),
                confidence: answer.confidence,
            },
            outcome: None,
        })
    }

    fn insert(&mut self, record: Record) -> Result<(), Error> {
        self.validate(&record)?;
        if self.records.contains_key(&record.decision_id) {
            return Err(Error::Duplicate);
        }
        if self.len() >= self.capacity {
            return Err(Error::Limit);
        }
        let mut staged = self.clone();
        staged.records.insert(record.decision_id.clone(), record);
        staged.encode()?;
        *self = staged;
        Ok(())
    }

    /// Explicit join only: exact decision ID, scope/question/version and label
    /// kind are required. Even identical repeated outcomes are refused.
    pub fn join(
        &mut self,
        decision_id: &str,
        identity: &Identity,
        outcome_id: &str,
        source: &str,
        label: Label,
    ) -> Result<(), Error> {
        self.check_identity(identity)?;
        if !identity_text(outcome_id) || !identity_text(source) {
            return Err(Error::Identity);
        }
        let record = self
            .records
            .get(decision_id)
            .ok_or(Error::MissingDecision)?;
        if &record.identity != identity {
            return Err(Error::Mismatch);
        }
        if record.outcome.is_some()
            || self.records.values().any(|r| {
                r.outcome
                    .as_ref()
                    .is_some_and(|o| o.outcome_id == outcome_id)
            })
        {
            return Err(Error::Duplicate);
        }
        let mut updated = record.clone();
        updated.outcome = Some(Outcome {
            outcome_id: outcome_id.into(),
            source: source.into(),
            label,
        });
        self.validate(&updated)?;
        let mut staged = self.clone();
        staged.records.insert(decision_id.into(), updated);
        staged.encode()?;
        *self = staged;
        Ok(())
    }

    fn validate(&self, record: &Record) -> Result<(), Error> {
        self.check_identity(&record.identity)?;
        if !identity_text(&record.decision_id) || !identity_text(&record.source) {
            return Err(Error::Identity);
        }
        let (labels, selected, probabilities, confidence, choice) = match &record.answer {
            Answer::Choice {
                labels,
                selected,
                probabilities,
                confidence,
            } => (labels, selected, probabilities, *confidence, true),
            Answer::Score {
                labels,
                selected,
                probabilities,
                confidence,
            } => (labels, selected, probabilities, *confidence, false),
        };
        if probabilities.len() != labels.len() {
            return Err(Error::Malformed);
        }
        let labels: Vec<_> = labels.iter().map(String::as_str).collect();
        let probabilities: Vec<_> = probabilities
            .iter()
            .map(|(k, v)| (k.as_str(), *v))
            .collect();
        // Both use identical distribution validation; retain Score order and
        // Choice kind separately rather than aliasing existing public types.
        let scale = Score::new(&labels).map_err(|_| Error::Malformed)?;
        if !matches!(
            scale.select(
                Ok(ScoreAnswer {
                    selected,
                    distribution: &probabilities,
                    confidence
                }),
                Probability::new(0).unwrap()
            ),
            Route::Ready(_)
        ) {
            return Err(Error::Malformed);
        }
        if let Some(outcome) = &record.outcome {
            if !identity_text(&outcome.outcome_id) || !identity_text(&outcome.source) {
                return Err(Error::Identity);
            }
            let observed = match (&outcome.label, choice) {
                (Label::Choice { label }, true) | (Label::Score { label }, false) => label,
                _ => return Err(Error::Mismatch),
            };
            if !labels.contains(&observed.as_str()) {
                return Err(Error::Mismatch);
            }
        }
        Ok(())
    }

    fn encode(&self) -> Result<Vec<u8>, Error> {
        let bytes = serde_json::to_vec(&Document {
            format: 1,
            scope: self.scope.clone(),
            records: self.records.values().cloned().collect(),
        })
        .map_err(|_| Error::Malformed)?;
        if bytes.len() > MAX_BYTES {
            return Err(Error::Limit);
        }
        Ok(bytes)
    }

    /// Sorted by exact decision ID; distributions sorted by exact label.
    /// Retains full provenance, not candidate payloads. Pending rows refuse the
    /// whole export, never emit partial training data. Caller handles all I/O.
    pub fn export(&self) -> Result<Vec<u8>, Error> {
        if self.records.values().any(|r| r.outcome.is_none()) {
            return Err(Error::Incomplete);
        }
        self.encode()
    }

    /// Atomically append complete rows from canonical export bytes. Unknown or
    /// missing fields, duplicates, noncanonical/tampered encodings, wrong types,
    /// invalid distributions, scope conflicts and pending rows are refused.
    /// Valid internally consistent edits on a fresh collector cannot be detected
    /// as forgery; provenance authentication remains caller-owned.
    pub fn import(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if bytes.len() > MAX_BYTES {
            return Err(Error::Limit);
        }
        let document: Document = serde_json::from_slice(bytes).map_err(|_| Error::Malformed)?;
        if document.format != 1 || document.scope != self.scope {
            return Err(Error::Mismatch);
        }
        if document.records.len() > self.capacity - self.len() {
            return Err(Error::Limit);
        }
        // Canonical equality also refuses duplicate fields, alternate numbers,
        // distribution order, duplicate JSON keys and trailing whitespace.
        if serde_json::to_vec(&document).map_err(|_| Error::Malformed)? != bytes {
            return Err(Error::Malformed);
        }
        let mut staged = self.clone();
        let mut previous: Option<&str> = None;
        for record in &document.records {
            if previous.is_some_and(|id| id >= record.decision_id.as_str()) {
                return Err(Error::Malformed);
            }
            previous = Some(&record.decision_id);
            let outcome = record.outcome.as_ref().ok_or(Error::Incomplete)?;
            let (Answer::Choice { probabilities, .. } | Answer::Score { probabilities, .. }) =
                &record.answer;
            if probabilities.windows(2).any(|p| p[0].0 >= p[1].0) {
                return Err(Error::Malformed);
            }
            if staged.records.values().any(|r| {
                r.outcome
                    .as_ref()
                    .is_some_and(|o| o.outcome_id == outcome.outcome_id)
            }) {
                return Err(Error::Duplicate);
            }
            staged.validate(record)?;
            if staged.records.contains_key(&record.decision_id) {
                return Err(Error::Duplicate);
            }
            staged
                .records
                .insert(record.decision_id.clone(), record.clone());
        }
        staged.encode()?;
        *self = staged;
        Ok(())
    }
}

fn owned_distribution(distribution: &[(&str, u32)]) -> Vec<(String, u32)> {
    let mut owned: Vec<(String, u32)> = distribution
        .iter()
        .map(|(k, v)| ((*k).into(), *v))
        .collect();
    owned.sort_by(|a, b| a.0.cmp(&b.0));
    owned
}
