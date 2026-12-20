//! Host-side typed `decide.ask` primitives. No wire/ABI registration or live client.
//!
//! Invoke on an adapter worker, never inside guest `handle`. This mock-only slice
//! is not a grant, provider-disclosure authorization or spend ledger. A future
//! live embedding must supply those before dispatch, not infer them from a model
//! name. Probabilities are fixed-point millionths so journal bytes are exact and
//! portable; confidence is backend-reported, not a claim of measured calibration.
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

pub mod calibration;

const SCALE: u32 = 1_000_000;
pub const MAX_QUESTIONS: usize = 32;
const MAX_RECORD_BYTES: usize = 1_048_576;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidRequest,
    InvalidAnswer,
    InvalidProbability,
    Backend,
    Conflict,
    MissingRecording,
    Journal,
}
pub type Result<T> = std::result::Result<T, Error>;

/// Exact probability in [0, 1], represented in millionths, never NaN/infinity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Probability(u32);
impl Probability {
    pub fn new(millionths: u32) -> Result<Self> {
        if millionths <= SCALE {
            Ok(Self(millionths))
        } else {
            Err(Error::InvalidProbability)
        }
    }
    pub fn millionths(self) -> u32 {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatePart {
    Text(String),
    Json(Value),
    /// An opaque reference only; this module never fetches images.
    ImageRef(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    Choice {
        instructions: String,
        options: Vec<String>,
    },
    /// Ordered levels; the score is the zero-based ordinal of the selected level.
    Score {
        instructions: String,
        levels: Vec<String>,
    },
    Noul {
        instructions: String,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecideAsk {
    pub id: String,
    pub model: String,
    pub state: Vec<StatePart>,
    pub questions: BTreeMap<String, Question>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Choice {
        choice: String,
        probabilities: BTreeMap<String, Probability>,
        confidence: Probability,
    },
    Score {
        score: u8,
        probabilities: BTreeMap<String, Probability>,
        confidence: Probability,
    },
    Noul {
        noul: Probability,
    },
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: u64,
    pub cost_microunits: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecideResult {
    pub answers: BTreeMap<String, Answer>,
    pub usage: Usage,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Routing {
    Act,
    Escalate,
}
impl Answer {
    /// Noul certainty is max(P(true), P(false)), not merely P(true). The caller
    /// still branches on `noul`: a confident false is not a true/approval vote.
    pub fn confidence(&self) -> Probability {
        match self {
            Self::Choice { confidence, .. } | Self::Score { confidence, .. } => *confidence,
            Self::Noul { noul } => Probability(noul.0.max(SCALE - noul.0)),
        }
    }
    pub fn route(&self, threshold: Probability) -> Routing {
        if self.confidence() >= threshold {
            Routing::Act
        } else {
            Routing::Escalate
        }
    }
}

fn labels_valid(labels: &[String]) -> bool {
    (2..=255).contains(&labels.len())
        && labels.iter().all(|s| !s.is_empty() && s.len() <= 1024)
        && labels
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            == labels.len()
}
impl DecideAsk {
    pub fn validate(&self) -> Result<()> {
        if self.id.is_empty()
            || self.id.len() > 256
            || self.model.is_empty()
            || self.model.len() > 256
            || self.state.is_empty()
            || self.questions.is_empty()
            || self.questions.len() > MAX_QUESTIONS
        {
            return Err(Error::InvalidRequest);
        }
        for (name, question) in &self.questions {
            let (instructions, labels) = match question {
                Question::Choice {
                    instructions,
                    options,
                } => (instructions, Some(options)),
                Question::Score {
                    instructions,
                    levels,
                } => (instructions, Some(levels)),
                Question::Noul { instructions } => (instructions, None),
            };
            if name.is_empty()
                || name.len() > 256
                || instructions.is_empty()
                || labels.is_some_and(|l| !labels_valid(l))
            {
                return Err(Error::InvalidRequest);
            }
        }
        request_budget(self)
    }
}

// Preflight borrowed inputs before request_json clones any caller-owned graph.
// These are host implementation limits, not a new wire/ABI contract. Bound
// recursion and small-value work independently of the complete encoded byte cap.
const MAX_JSON_DEPTH: usize = 64;
const MAX_JSON_VALUES: usize = 131_072;
struct RequestBudget {
    bytes: usize,
    values: usize,
}
impl RequestBudget {
    fn charge(&mut self, bytes: usize) -> Result<()> {
        self.bytes = self.bytes.checked_sub(bytes).ok_or(Error::InvalidRequest)?;
        Ok(())
    }
    fn text(&mut self, text: &str) -> Result<()> {
        // UTF-8 passes through unchanged. Reject oversized strings in O(1)
        // before scanning; serde_json escapes ASCII controls, quote and backslash.
        self.charge(2)?;
        self.charge(text.len())?;
        for byte in text.bytes() {
            self.charge(match byte {
                b'"' | b'\\' | b'\x08' | b'\t' | b'\n' | b'\x0c' | b'\r' => 1,
                0..=0x1f => 5,
                _ => 0,
            })?;
        }
        Ok(())
    }
    fn value(&mut self, value: &Value, depth: usize) -> Result<()> {
        if depth > MAX_JSON_DEPTH {
            return Err(Error::InvalidRequest);
        }
        self.values = self.values.checked_sub(1).ok_or(Error::InvalidRequest)?;
        match value {
            Value::Null => self.charge(4),
            Value::Bool(v) => self.charge(if *v { 4 } else { 5 }),
            // Display borrows arbitrary-precision digits too; never materialize
            // an input-sized String just to discover that it exceeds the budget.
            Value::Number(n) => {
                use std::fmt::Write;
                write!(self, "{n}").map_err(|_| Error::InvalidRequest)
            }
            Value::String(s) => self.text(s),
            Value::Array(items) => {
                self.charge(2)?;
                self.charge(items.len().saturating_sub(1))?;
                for item in items {
                    self.value(item, depth + 1)?;
                }
                Ok(())
            }
            Value::Object(items) => {
                self.charge(2)?;
                self.charge(items.len().saturating_sub(1))?;
                for (key, item) in items {
                    self.text(key)?;
                    self.charge(1)?; // colon
                    self.value(item, depth + 1)?;
                }
                Ok(())
            }
        }
    }
}
impl std::fmt::Write for RequestBudget {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        self.charge(text.len()).map_err(|_| std::fmt::Error)
    }
}
fn request_budget(r: &DecideAsk) -> Result<()> {
    let mut budget = RequestBudget {
        bytes: MAX_RECORD_BYTES,
        values: MAX_JSON_VALUES,
    };
    // Count the same compact JSON shape as request_json, without constructing it.
    budget.charge(r#"{"id":,"model":,"state":[],"questions":{}}"#.len())?;
    budget.text(&r.id)?;
    budget.text(&r.model)?;
    budget.charge(r.state.len().saturating_sub(1))?;
    for part in &r.state {
        match part {
            StatePart::Text(s) => {
                budget.charge(r#"{"text":}"#.len())?;
                budget.text(s)?;
            }
            StatePart::ImageRef(s) => {
                budget.charge(r#"{"image_ref":}"#.len())?;
                budget.text(s)?;
            }
            StatePart::Json(value) => {
                budget.charge(r#"{"json":}"#.len())?;
                budget.value(value, 0)?;
            }
        }
    }
    budget.charge(r.questions.len().saturating_sub(1))?;
    for (name, question) in &r.questions {
        budget.text(name)?;
        budget.charge(1)?;
        let (instructions, labels) = match question {
            Question::Choice {
                instructions,
                options,
            } => {
                budget.charge(r#"{"kind":"choice","instructions":,"options":[]}"#.len())?;
                (instructions, Some(options))
            }
            Question::Score {
                instructions,
                levels,
            } => {
                budget.charge(r#"{"kind":"score","instructions":,"levels":[]}"#.len())?;
                (instructions, Some(levels))
            }
            Question::Noul { instructions } => {
                budget.charge(r#"{"kind":"noul","instructions":}"#.len())?;
                (instructions, None)
            }
        };
        budget.text(instructions)?;
        if let Some(labels) = labels {
            budget.charge(labels.len().saturating_sub(1))?;
            for label in labels {
                budget.text(label)?;
            }
        }
    }
    Ok(())
}
fn distribution(labels: &[String], probabilities: &BTreeMap<String, Probability>) -> bool {
    labels.len() == probabilities.len()
        && labels.iter().all(|k| probabilities.contains_key(k))
        && probabilities.values().map(|p| u64::from(p.0)).sum::<u64>() == u64::from(SCALE)
}
impl DecideResult {
    pub fn validate(&self, request: &DecideAsk) -> Result<()> {
        request.validate()?;
        if self.answers.len() != request.questions.len() {
            return Err(Error::InvalidAnswer);
        }
        for (name, question) in &request.questions {
            let valid = match (question, self.answers.get(name)) {
                (
                    Question::Choice { options, .. },
                    Some(Answer::Choice {
                        choice,
                        probabilities,
                        ..
                    }),
                ) => options.contains(choice) && distribution(options, probabilities),
                (
                    Question::Score { levels, .. },
                    Some(Answer::Score {
                        score,
                        probabilities,
                        ..
                    }),
                ) => usize::from(*score) < levels.len() && distribution(levels, probabilities),
                (Question::Noul { .. }, Some(Answer::Noul { .. })) => true,
                _ => false,
            };
            if !valid {
                return Err(Error::InvalidAnswer);
            }
        }
        Ok(())
    }
}

/// Each invocation sees only one question and the common immutable state/model:
/// no sibling questions or answers. Implementations must be safe for parallel use.
/// An error/panic never publishes a partial result and is never auto-retried.
pub trait Backend: Sync {
    fn answer(
        &self,
        model: &str,
        state: &[StatePart],
        question: &Question,
    ) -> Result<(Answer, Usage)>;
}
/// Deterministic mock selecting the first offered label, with certain confidence.
/// It contains no network or environment-secret access.
pub struct MockBackend;
impl Backend for MockBackend {
    fn answer(&self, _: &str, _: &[StatePart], question: &Question) -> Result<(Answer, Usage)> {
        let probabilities = |labels: &[String]| {
            labels
                .iter()
                .enumerate()
                .map(|(i, s)| (s.clone(), Probability(if i == 0 { SCALE } else { 0 })))
                .collect()
        };
        let answer = match question {
            Question::Choice { options, .. } => Answer::Choice {
                choice: options.first().ok_or(Error::InvalidRequest)?.clone(),
                probabilities: probabilities(options),
                confidence: Probability(SCALE),
            },
            Question::Score { levels, .. } => Answer::Score {
                score: 0,
                probabilities: probabilities(levels),
                confidence: Probability(SCALE),
            },
            Question::Noul { .. } => Answer::Noul {
                noul: Probability(SCALE),
            },
        };
        Ok((answer, Usage::default()))
    }
}
fn evaluate(request: &DecideAsk, backend: &impl Backend) -> Result<DecideResult> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = request
            .questions
            .iter()
            .map(|(name, question)| {
                (
                    name,
                    scope.spawn(move || backend.answer(&request.model, &request.state, question)),
                )
            })
            .collect();
        let mut result = DecideResult {
            answers: BTreeMap::new(),
            usage: Usage::default(),
        };
        // Join every worker even after failure, so scope never silently propagates
        // an unjoined sibling panic. Result ordering is independent of scheduling.
        let mut error = None;
        for (name, handle) in handles {
            match handle.join().unwrap_or(Err(Error::Backend)) {
                Ok((answer, usage)) => {
                    result.answers.insert(name.clone(), answer);
                    match (
                        result.usage.input_tokens.checked_add(usage.input_tokens),
                        result
                            .usage
                            .cost_microunits
                            .checked_add(usage.cost_microunits),
                    ) {
                        (Some(tokens), Some(cost)) => {
                            result.usage = Usage {
                                input_tokens: tokens,
                                cost_microunits: cost,
                            }
                        }
                        _ => error = Some(Error::InvalidAnswer),
                    }
                }
                Err(e) => error = Some(e),
            }
        }
        if let Some(e) = error {
            return Err(e);
        }
        result.validate(request)?;
        Ok(result)
    })
}

/// Private host journal, deliberately separate from frozen runtime journal/ABI.
/// IDs are single-use within this journal. A durable pending claim precedes the
/// backend; failed/ambiguous calls remain pending and cannot be resent by `ask`.
/// `replay` has no backend parameter and verifies the complete original request.
pub struct Journal {
    conn: Connection,
}
impl Journal {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path).map_err(|_| Error::Journal)?;
        crate::sqlite::busy_timeout(&conn, std::time::Duration::from_secs(5))
            .map_err(|_| Error::Journal)?;
        crate::sqlite::wal_full(&conn).map_err(|_| Error::Journal)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS typed_decisions (
            id TEXT PRIMARY KEY, request BLOB NOT NULL, result BLOB
        );",
        )
        .map_err(|_| Error::Journal)?;
        Ok(Self { conn })
    }
    pub fn ask(&mut self, request: &DecideAsk, backend: &impl Backend) -> Result<DecideResult> {
        request.validate()?;
        let raw = request_json(request).to_string().into_bytes();
        let changed = self
            .conn
            .execute(
                "INSERT INTO typed_decisions(id,request) VALUES(?,?) ON CONFLICT(id) DO NOTHING",
                params![request.id, raw],
            )
            .map_err(|_| Error::Journal)?;
        if changed != 1 {
            return Err(Error::Conflict);
        }
        let result = evaluate(request, backend)?;
        let bytes = result_json(&result).to_string().into_bytes();
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(Error::InvalidAnswer);
        }
        let changed = self
            .conn
            .execute(
                "UPDATE typed_decisions SET result=? WHERE id=? AND request=? AND result IS NULL",
                params![bytes, request.id, raw],
            )
            .map_err(|_| Error::Journal)?;
        if changed != 1 {
            return Err(Error::Conflict);
        }
        Ok(result)
    }
    /// Exact persisted answer bytes, suitable for an embedding host's journal.
    /// No reserialization, model call, threshold tuning or invented missing reply.
    pub fn replay_bytes(&self, request: &DecideAsk) -> Result<Vec<u8>> {
        request.validate()?;
        let row: Option<(Vec<u8>, Option<Vec<u8>>)> = self
            .conn
            .query_row(
                "SELECT request,result FROM typed_decisions WHERE id=?",
                [&request.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|_| Error::Journal)?;
        let (original, bytes) = row.ok_or(Error::MissingRecording)?;
        if original != request_json(request).to_string().as_bytes() {
            return Err(Error::Conflict);
        }
        let bytes = bytes.ok_or(Error::MissingRecording)?;
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(Error::InvalidAnswer);
        }
        let result = parse_result(&bytes)?;
        result.validate(request)?;
        if result_json(&result).to_string().as_bytes() != bytes {
            return Err(Error::InvalidAnswer);
        }
        Ok(bytes)
    }
    pub fn replay(&self, request: &DecideAsk) -> Result<DecideResult> {
        parse_result(&self.replay_bytes(request)?)
    }
}

fn request_json(r: &DecideAsk) -> Value {
    let state: Vec<_> = r
        .state
        .iter()
        .map(|s| match s {
            StatePart::Text(s) => json!({"text":s}),
            StatePart::Json(s) => json!({"json":s}),
            StatePart::ImageRef(s) => json!({"image_ref":s}),
        })
        .collect();
    let questions: BTreeMap<_, _> = r
        .questions
        .iter()
        .map(|(name, q)| {
            (
                name,
                match q {
                    Question::Choice {
                        instructions,
                        options,
                    } => json!({"kind":"choice","instructions":instructions,"options":options}),
                    Question::Score {
                        instructions,
                        levels,
                    } => json!({"kind":"score","instructions":instructions,"levels":levels}),
                    Question::Noul { instructions } => {
                        json!({"kind":"noul","instructions":instructions})
                    }
                },
            )
        })
        .collect();
    json!({"id":r.id,"model":r.model,"state":state,"questions":questions})
}
fn result_json(r: &DecideResult) -> Value {
    let probs = |p: &BTreeMap<String, Probability>| {
        p.iter()
            .map(|(k, v)| (k.clone(), v.0))
            .collect::<BTreeMap<_, _>>()
    };
    let answers: BTreeMap<_, _> = r.answers.iter().map(|(name, a)| (name, match a {
        Answer::Choice { choice, probabilities, confidence } => json!({"kind":"choice","choice":choice,"probabilities":probs(probabilities),"confidence":confidence.0}),
        Answer::Score { score, probabilities, confidence } => json!({"kind":"score","score":score,"probabilities":probs(probabilities),"confidence":confidence.0}),
        Answer::Noul { noul } => json!({"kind":"noul","noul":noul.0}),
    })).collect();
    json!({"answers":answers,"usage":{"input_tokens":r.usage.input_tokens,"cost_microunits":r.usage.cost_microunits}})
}
fn parse_result(bytes: &[u8]) -> Result<DecideResult> {
    let v: Value = serde_json::from_slice(bytes).map_err(|_| Error::InvalidAnswer)?;
    let uint = |v: &Value| v.as_u64().ok_or(Error::InvalidAnswer);
    let prob =
        |v: &Value| Probability::new(u32::try_from(uint(v)?).map_err(|_| Error::InvalidAnswer)?);
    let mut answers = BTreeMap::new();
    for (name, a) in v["answers"].as_object().ok_or(Error::InvalidAnswer)? {
        let answer = match a["kind"].as_str() {
            Some("choice" | "score") => {
                let probabilities = a["probabilities"]
                    .as_object()
                    .ok_or(Error::InvalidAnswer)?
                    .iter()
                    .map(|(k, v)| Ok((k.clone(), prob(v)?)))
                    .collect::<Result<_>>()?;
                let confidence = prob(&a["confidence"])?;
                if a["kind"] == "choice" {
                    Answer::Choice {
                        choice: a["choice"].as_str().ok_or(Error::InvalidAnswer)?.into(),
                        probabilities,
                        confidence,
                    }
                } else {
                    Answer::Score {
                        score: u8::try_from(uint(&a["score"])?)
                            .map_err(|_| Error::InvalidAnswer)?,
                        probabilities,
                        confidence,
                    }
                }
            }
            Some("noul") => Answer::Noul {
                noul: prob(&a["noul"])?,
            },
            _ => return Err(Error::InvalidAnswer),
        };
        answers.insert(name.clone(), answer);
    }
    Ok(DecideResult {
        answers,
        usage: Usage {
            input_tokens: uint(&v["usage"]["input_tokens"])?,
            cost_microunits: uint(&v["usage"]["cost_microunits"])?,
        },
    })
}
