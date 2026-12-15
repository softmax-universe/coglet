//! Opt-in pure consumption of caller-supplied offline host Score results.
#![doc = include_str!("../RECORDED_SCORE.md")]

use crate::decision::{AnswerError, Probability};
use crate::score::{OrderedScore, ScoreAnswer, ScoreFallback, ScoreRoute};
use crate::weighted_score::{self, Answer, Term};
use serde::de::{self, DeserializeSeed, MapAccess, Visitor};
use std::{cmp::Ordering, collections::BTreeMap, fmt};

pub const MAX_RECORD_BYTES: usize = 1_048_576;
const MAX_VALUES: usize = 32_768;
const MAX_DEPTH: usize = 8;
pub const MAX_QUESTIONS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordedScoreError {
    Malformed,
    MissingQuestion,
    Backend,
    CandidateMismatch,
    Policy(weighted_score::Error),
}

/// Local projection only; original order is retained to refuse accidental reuse.
#[derive(Debug, PartialEq, Eq)]
pub struct RecordedScore {
    ordinal: usize,
    probabilities: Vec<(String, u32)>,
    confidence: u32,
    labels: Vec<String>,
}
impl RecordedScore {
    fn distribution(&self) -> Vec<(&str, u32)> {
        self.probabilities
            .iter()
            .map(|(k, v)| (k.as_str(), *v))
            .collect()
    }
    pub fn select<'a, T>(
        &self,
        scale: &OrderedScore<'a, T>,
        threshold: Probability,
    ) -> ScoreRoute<'a, T> {
        if !scale.labels().eq(self.labels.iter().map(String::as_str)) {
            return ScoreRoute::Fallback(ScoreFallback::Malformed);
        }
        let probabilities = self.distribution();
        scale.select(
            Ok(ScoreAnswer {
                ordinal: self.ordinal,
                probabilities: &probabilities,
                confidence: self.confidence,
            }),
            threshold,
        )
    }
}
fn envelope(bytes: &[u8]) -> Result<Node, RecordedScoreError> {
    use RecordedScoreError::Malformed;
    if bytes.len() > MAX_RECORD_BYTES {
        return Err(Malformed);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Malformed)?;
    let mut remaining = MAX_VALUES;
    let mut deserializer = serde_json::Deserializer::from_str(text);
    let root = NodeSeed {
        remaining: &mut remaining,
        depth: 0,
    }
    .deserialize(&mut deserializer)
    .map_err(|_| Malformed)?;
    deserializer.end().map_err(|_| Malformed)?;
    let map = root.object()?;
    exact(map, &["answers", "usage"])?;
    let usage = map["usage"].object()?;
    exact(usage, &["cost_microunits", "input_tokens"])?;
    usage["cost_microunits"].uint()?;
    usage["input_tokens"].uint()?;
    let answers = map["answers"].object()?;
    if answers.is_empty()
        || answers.len() > MAX_QUESTIONS
        || answers.keys().any(|k| k.is_empty() || k.len() > 256)
    {
        return Err(Malformed);
    }
    Ok(root)
}
fn project<T>(
    answer: &Node,
    scale: &OrderedScore<'_, T>,
) -> Result<RecordedScore, RecordedScoreError> {
    use RecordedScoreError::Malformed;
    let answer = answer.object()?;
    exact(answer, &["kind", "score", "probabilities", "confidence"])?;
    if answer["kind"].text()? != "score" {
        return Err(Malformed);
    }
    let ordinal = usize::try_from(answer["score"].uint()?).map_err(|_| Malformed)?;
    let probabilities = answer["probabilities"].object()?;
    if probabilities.len() != scale.labels().count() {
        return Err(Malformed);
    }
    let probabilities = probabilities
        .iter()
        .map(|(k, v)| Ok((k.clone(), u32::try_from(v.uint()?).map_err(|_| Malformed)?)))
        .collect::<Result<Vec<_>, RecordedScoreError>>()?;
    let confidence = u32::try_from(answer["confidence"].uint()?).map_err(|_| Malformed)?;
    let recorded = RecordedScore {
        ordinal,
        probabilities,
        confidence,
        labels: scale.labels().map(str::to_owned).collect(),
    };
    if !matches!(
        recorded.select(scale, Probability::new(0).unwrap()),
        ScoreRoute::Selected(_)
    ) {
        return Err(Malformed);
    }
    Ok(recorded)
}
/// Full structural envelope validation; unrelated answers are not policy-validated.
pub fn decode_recorded_score<T>(
    bytes: &[u8],
    question: &str,
    scale: &OrderedScore<'_, T>,
) -> Result<RecordedScore, RecordedScoreError> {
    if question.is_empty() || question.len() > 256 {
        return Err(RecordedScoreError::Malformed);
    }
    let root = envelope(bytes)?;
    project(
        root.object()?["answers"]
            .object()?
            .get(question)
            .ok_or(RecordedScoreError::MissingQuestion)?,
        scale,
    )
}
pub fn route_recorded_score<'a, T>(
    record: Result<&[u8], AnswerError>,
    question: &str,
    scale: &OrderedScore<'a, T>,
    threshold: Probability,
) -> Result<ScoreRoute<'a, T>, RecordedScoreError> {
    let bytes = record.map_err(backend)?;
    Ok(decode_recorded_score(bytes, question, scale)?.select(scale, threshold))
}
fn backend(error: AnswerError) -> RecordedScoreError {
    match error {
        AnswerError::Backend => RecordedScoreError::Backend,
        AnswerError::Malformed => RecordedScoreError::Malformed,
    }
}

/// The name/bytes association is asserted by the caller, not authenticated by JSON.
#[derive(Debug)]
pub struct CandidateRecord<'a> {
    pub candidate: &'a str,
    pub result: Result<&'a [u8], AnswerError>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Selection<'a, T> {
    Selected {
        value: &'a T,
        score: weighted_score::Score,
    },
    /// Equal exact composite ratios never pick by iteration order.
    Abstain,
}
/// Rank exact caller-owned legal options using one complete host result per option.
/// Every answer of every candidate (including losers/zero-weight terms) validates
/// before any selection. No result or input is mutated and no value is invoked.
pub fn select_recorded_candidates<'a, T, U>(
    options: &'a [(&str, T)],
    terms: &[Term<'_, U>],
    records: &[CandidateRecord<'_>],
) -> Result<Selection<'a, T>, RecordedScoreError> {
    use RecordedScoreError::{CandidateMismatch, Malformed, Policy};
    crate::decision::LegalMenu::new(options).map_err(|_| CandidateMismatch)?;
    if records.len() != options.len() {
        return Err(CandidateMismatch);
    }
    if terms.is_empty() || terms.len() > MAX_QUESTIONS {
        return Err(Malformed);
    }
    // Association must be complete and unique before decoding any candidate.
    for (i, record) in records.iter().enumerate() {
        if !options.iter().any(|(name, _)| *name == record.candidate)
            || records[..i].iter().any(|r| r.candidate == record.candidate)
        {
            return Err(CandidateMismatch);
        }
    }
    let mut best = None;
    let mut tied = false;
    for (name, value) in options {
        let record = records
            .iter()
            .find(|r| r.candidate == *name)
            .ok_or(CandidateMismatch)?;
        let root = envelope(record.result.map_err(backend)?)?;
        let answers = root.object()?["answers"].object()?;
        if answers.len() != terms.len() {
            return Err(Malformed);
        }
        let decoded = terms
            .iter()
            .map(|term| {
                project(
                    answers
                        .get(term.name)
                        .ok_or(RecordedScoreError::MissingQuestion)?,
                    term.scale,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        let distributions: Vec<_> = decoded.iter().map(RecordedScore::distribution).collect();
        let views: Vec<_> = terms
            .iter()
            .zip(&decoded)
            .zip(&distributions)
            .map(|((term, score), distribution)| Answer {
                name: term.name,
                answer: Ok(ScoreAnswer {
                    ordinal: score.ordinal,
                    probabilities: distribution,
                    confidence: score.confidence,
                }),
            })
            .collect();
        let score = weighted_score::compose(terms, &views).map_err(Policy)?;
        match best {
            None => best = Some((value, score)),
            Some((_, prior)) => match score.compare(prior) {
                Ordering::Greater => {
                    best = Some((value, score));
                    tied = false;
                }
                Ordering::Equal => tied = true,
                Ordering::Less => (),
            },
        }
    }
    let (value, score) = best.ok_or(CandidateMismatch)?;
    Ok(if tied {
        Selection::Abstain
    } else {
        Selection::Selected { value, score }
    })
}

// Host results contain only objects, strings and unsigned integers. Deserialize
// without Value's last-key-wins behavior. Bound depth, total nodes, map entries
// and UTF-8 string bytes before storing/cloning. The byte ceiling also bounds
// serde_json's escaped-string scratch buffer. No arrays or floats are admitted.
#[derive(Debug)]
enum Node {
    Object(BTreeMap<String, Node>),
    Text(String),
    Uint(u64),
}
impl Node {
    fn object(&self) -> Result<&BTreeMap<String, Node>, RecordedScoreError> {
        match self {
            Self::Object(v) => Ok(v),
            _ => Err(RecordedScoreError::Malformed),
        }
    }
    fn text(&self) -> Result<&str, RecordedScoreError> {
        match self {
            Self::Text(v) => Ok(v),
            _ => Err(RecordedScoreError::Malformed),
        }
    }
    fn uint(&self) -> Result<u64, RecordedScoreError> {
        match self {
            Self::Uint(v) => Ok(*v),
            _ => Err(RecordedScoreError::Malformed),
        }
    }
}
fn exact(object: &BTreeMap<String, Node>, fields: &[&str]) -> Result<(), RecordedScoreError> {
    if object.len() != fields.len() || fields.iter().any(|f| !object.contains_key(*f)) {
        Err(RecordedScoreError::Malformed)
    } else {
        Ok(())
    }
}
struct NodeSeed<'a> {
    remaining: &'a mut usize,
    depth: usize,
}
impl<'de> DeserializeSeed<'de> for NodeSeed<'_> {
    type Value = Node;
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Node, D::Error> {
        if self.depth > MAX_DEPTH || *self.remaining == 0 {
            return Err(de::Error::custom("record complexity limit"));
        }
        *self.remaining -= 1;
        deserializer.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for NodeSeed<'_> {
    type Value = Node;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("bounded host result object, string or unsigned integer")
    }
    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Node, E> {
        Ok(Node::Uint(value))
    }
    fn visit_str<E: de::Error>(self, value: &str) -> Result<Node, E> {
        if value.len() > 1024 {
            return Err(E::custom("string limit"));
        }
        Ok(Node::Text(value.to_owned()))
    }
    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Node, M::Error> {
        let mut result = BTreeMap::new();
        while let Some(key) = map.next_key_seed(KeySeed)? {
            if result.len() >= 255 || result.contains_key(&key) {
                return Err(de::Error::custom("object limit or duplicate field"));
            }
            let value = map.next_value_seed(NodeSeed {
                remaining: self.remaining,
                depth: self.depth + 1,
            })?;
            result.insert(key, value);
        }
        Ok(Node::Object(result))
    }
}
struct KeySeed;
impl<'de> DeserializeSeed<'de> for KeySeed {
    type Value = String;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<String, D::Error> {
        d.deserialize_str(self)
    }
}
impl Visitor<'_> for KeySeed {
    type Value = String;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("bounded field name")
    }
    fn visit_str<E: de::Error>(self, key: &str) -> Result<String, E> {
        if key.is_empty() || key.len() > 1024 {
            return Err(E::custom("field name limit"));
        }
        Ok(key.to_owned())
    }
}
