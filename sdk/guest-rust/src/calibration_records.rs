//! Caller-owned, offline calibration records. No I/O, inference or authority.
//!
//! Record already-authorized Choice/Score answers, then explicitly join caller
//! labels. Reported confidence and correctness are independent; neither an argmax
//! nor a correct label is inferred. Identities are byte-exact (no normalization).
//! Export refuses pending decisions. Import joins complete records against the
//! receiver's original recorded decisions: it is not an unauthenticated way to
//! replace provenance. Reconstruct those decisions from caller-owned recordings
//! before importing. No digest can authenticate arbitrary caller-supplied data.
use crate::decision::{ChoiceAnswer, LegalMenu, Probability, Selection};
use crate::score::{OrderedScore, ScoreAnswer, ScoreRoute};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_ROWS: usize = 8192;
pub const MAX_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_TEXT_BYTES: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("invalid identity, reference, menu, answer or label")]
    Invalid,
    #[error("duplicate decision or outcome ID")]
    Duplicate,
    #[error("decision is missing")]
    Missing,
    #[error("scope, question, version or recorded provenance mismatch")]
    Mismatch,
    #[error("finite row or UTF-8 byte limit exceeded")]
    Limit,
    #[error("pending decision cannot be exported")]
    Pending,
    #[error("malformed or incomplete calibration JSON")]
    Json,
}

/// Caller-defined semantic identity. Change version when the question changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub scope: String,
    pub question: String,
    pub version: String,
}

/// Explicit label, supplied independently of the recorded answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Label {
    Choice(String),
    Score(usize),
}

/// Immutable copies of caller references; never dereferenced by this module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub recording: String,
    pub state_ref: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    labels: Vec<String>,
    selected: Label,
    probabilities: Vec<u32>,
    confidence_millionths: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    decision_id: String,
    identity: Identity,
    provenance: Provenance,
    answer: Answer,
}

/// Outcome identity and provenance are caller assertions, not measured truth.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    pub outcome_id: String,
    pub decision_id: String,
    pub identity: Identity,
    pub recording: String,
    pub label: Label,
    pub correct: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Row {
    decision: Decision,
    outcome: Option<Outcome>,
}

// Separate non-optional import types reject null/missing partial records.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompleteRow {
    decision: Decision,
    outcome: Outcome,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Import {
    format: u32,
    scope: String,
    rows: Vec<CompleteRow>,
}
#[derive(Serialize)]
struct Export<'a> {
    format: u32,
    scope: &'a str,
    rows: Vec<&'a Row>,
}

/// Finite in-memory store. Mutations validate a private candidate before commit.
/// IDs are unique across both question kinds; outcome IDs are unique separately.
/// Accessors expose no mutable references to retained records.
#[derive(Debug, Clone)]
pub struct Collector {
    scope: String,
    max_rows: usize,
    max_bytes: usize,
    rows: BTreeMap<String, Row>,
}

fn text(s: &str) -> Result<(), Error> {
    if s.is_empty() || s.len() > MAX_TEXT_BYTES {
        Err(Error::Invalid)
    } else {
        Ok(())
    }
}
impl Collector {
    pub fn new(scope: &str, max_rows: usize, max_bytes: usize) -> Result<Self, Error> {
        text(scope)?;
        if max_rows == 0 || max_rows > MAX_ROWS || max_bytes == 0 || max_bytes > MAX_BYTES {
            return Err(Error::Limit);
        }
        let store = Self {
            scope: scope.into(),
            max_rows,
            max_bytes,
            rows: BTreeMap::new(),
        };
        store.check_size()?;
        Ok(store)
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    pub fn outcome(&self, decision_id: &str) -> Option<&Outcome> {
        self.rows.get(decision_id)?.outcome.as_ref()
    }

    fn identity(&self, id: &Identity) -> Result<(), Error> {
        text(&id.scope)?;
        text(&id.question)?;
        text(&id.version)?;
        if id.scope != self.scope {
            return Err(Error::Mismatch);
        }
        Ok(())
    }

    /// Copies labels and answer only, never candidate payloads or callbacks.
    pub fn record_choice<T>(
        &mut self,
        decision_id: &str,
        identity: &Identity,
        provenance: &Provenance,
        menu: &LegalMenu<'_, T>,
        answer: ChoiceAnswer<'_>,
    ) -> Result<(), Error> {
        if !matches!(
            menu.select(Ok(answer), Probability::new(0).unwrap()),
            Selection::Selected(_)
        ) {
            return Err(Error::Invalid);
        }
        let labels: Vec<String> = menu.labels().map(str::to_owned).collect();
        let probabilities = labels
            .iter()
            .map(|label| {
                answer
                    .probabilities
                    .iter()
                    .find(|(key, _)| key == label)
                    .unwrap()
                    .1
            })
            .collect();
        self.record(
            decision_id,
            identity,
            provenance,
            Answer {
                labels,
                selected: Label::Choice(answer.choice.into()),
                probabilities,
                confidence_millionths: answer.confidence,
            },
        )
    }

    pub fn record_score<T>(
        &mut self,
        decision_id: &str,
        identity: &Identity,
        provenance: &Provenance,
        scale: &OrderedScore<'_, T>,
        answer: ScoreAnswer<'_>,
    ) -> Result<(), Error> {
        if !matches!(
            scale.select(Ok(answer), Probability::new(0).unwrap()),
            ScoreRoute::Selected(_)
        ) {
            return Err(Error::Invalid);
        }
        let labels: Vec<String> = scale.labels().map(str::to_owned).collect();
        let probabilities = labels
            .iter()
            .map(|label| {
                answer
                    .probabilities
                    .iter()
                    .find(|(key, _)| key == label)
                    .unwrap()
                    .1
            })
            .collect();
        self.record(
            decision_id,
            identity,
            provenance,
            Answer {
                labels,
                selected: Label::Score(answer.ordinal),
                probabilities,
                confidence_millionths: answer.confidence,
            },
        )
    }

    fn record(
        &mut self,
        id: &str,
        identity: &Identity,
        provenance: &Provenance,
        answer: Answer,
    ) -> Result<(), Error> {
        text(id)?;
        self.identity(identity)?;
        text(&provenance.recording)?;
        text(&provenance.state_ref)?;
        if self.rows.contains_key(id) {
            return Err(Error::Duplicate);
        }
        if self.len() >= self.max_rows {
            return Err(Error::Limit);
        }
        let mut next = self.clone();
        next.rows.insert(
            id.into(),
            Row {
                decision: Decision {
                    decision_id: id.into(),
                    identity: identity.clone(),
                    provenance: provenance.clone(),
                    answer,
                },
                outcome: None,
            },
        );
        next.check_size()?;
        *self = next;
        Ok(())
    }

    /// Explicit once-only join; never derives correctness from the label.
    pub fn join(&mut self, outcome: &Outcome) -> Result<(), Error> {
        text(&outcome.outcome_id)?;
        text(&outcome.recording)?;
        text(&outcome.decision_id)?;
        self.identity(&outcome.identity)?;
        let row = self.rows.get(&outcome.decision_id).ok_or(Error::Missing)?;
        if row.decision.identity != outcome.identity {
            return Err(Error::Mismatch);
        }
        if row.outcome.is_some()
            || self.rows.values().any(|r| {
                r.outcome
                    .as_ref()
                    .is_some_and(|o| o.outcome_id == outcome.outcome_id)
            })
        {
            return Err(Error::Duplicate);
        }
        match (&row.decision.answer.selected, &outcome.label) {
            (Label::Choice(_), Label::Choice(s)) if row.decision.answer.labels.contains(s) => {}
            (Label::Score(_), Label::Score(n)) if *n < row.decision.answer.labels.len() => {}
            _ => return Err(Error::Invalid),
        }
        let mut next = self.clone();
        next.rows.get_mut(&outcome.decision_id).unwrap().outcome = Some(outcome.clone());
        next.check_size()?;
        *self = next;
        Ok(())
    }

    fn bytes(&self) -> Result<Vec<u8>, Error> {
        serde_json::to_vec(&Export {
            format: 1,
            scope: &self.scope,
            rows: self.rows.values().collect(),
        })
        .map_err(|_| Error::Json)
    }
    fn check_size(&self) -> Result<(), Error> {
        if self.len() > self.max_rows || self.bytes()?.len() > self.max_bytes {
            Err(Error::Limit)
        } else {
            Ok(())
        }
    }

    /// Deterministic compact UTF-8 JSON, sorted by decision ID, no trailing newline.
    /// No partial record is silently dropped or assigned a default outcome.
    pub fn export(&self) -> Result<Vec<u8>, Error> {
        if self.rows.values().any(|r| r.outcome.is_none()) {
            return Err(Error::Pending);
        }
        self.bytes()
    }

    /// Atomically imports complete joins against original locally recorded inputs.
    /// Unknown/missing/duplicate fields and non-integer/bool numbers are rejected.
    /// Any existing joined decision (even identical) is a duplicate, not an upsert.
    pub fn import(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if bytes.len() > self.max_bytes {
            return Err(Error::Limit);
        }
        // Serde's derived struct reader also accepts positional JSON arrays.
        // Require named objects at every record boundary without round-tripping
        // through Value (which would erase duplicate-key evidence).
        let shape: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| Error::Json)?;
        if !shape.is_object() {
            return Err(Error::Json);
        }
        let rows = shape
            .get("rows")
            .and_then(|v| v.as_array())
            .ok_or(Error::Json)?;
        if rows.len() > self.max_rows {
            return Err(Error::Limit);
        }
        for row in rows {
            for path in [
                "",
                "/decision",
                "/decision/identity",
                "/decision/provenance",
                "/decision/answer",
                "/outcome",
                "/outcome/identity",
            ] {
                if !row.pointer(path).is_some_and(|v| v.is_object()) {
                    return Err(Error::Json);
                }
            }
        }
        let data: Import = serde_json::from_slice(bytes).map_err(|_| Error::Json)?;
        if data.format != 1 || data.scope != self.scope {
            return Err(Error::Mismatch);
        }
        if data.rows.len() > self.max_rows {
            return Err(Error::Limit);
        }
        let mut next = self.clone();
        for row in data.rows {
            let original = next
                .rows
                .get(&row.decision.decision_id)
                .ok_or(Error::Missing)?;
            // Full comparison authenticates to caller's retained recording, not
            // to attacker-provided hashes or self-described semantic identities.
            if original.decision != row.decision
                || row.outcome.decision_id != row.decision.decision_id
            {
                return Err(Error::Mismatch);
            }
            next.join(&row.outcome)?;
        }
        next.check_size()?;
        *self = next;
        Ok(())
    }
}
