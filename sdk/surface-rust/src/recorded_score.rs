//! Opt-in offline consumption of the host's `Journal::replay_bytes` Score result.
//!
//! Records contain no request ID. The caller must correlate the original request
//! and retain freshness, legality and grant checks. Ready grants no authority.

#![doc = include_str!("../RECORDED_SCORE.md")]

use crate::decision::{AnswerError, Escalation, Probability, Route};
use crate::score::{Score, ScoreAnswer, ScoreSelection};
use serde::de::{self, DeserializeSeed, MapAccess, Visitor};
use std::{collections::BTreeMap, fmt};

/// Same byte ceiling as the host journal; checked before UTF-8 or JSON work.
pub const MAX_RECORD_BYTES: usize = 1_048_576;
const MAX_VALUES: usize = 32_768;
const MAX_DEPTH: usize = 8;

/// Refusals carry no selected result or backend error text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordedScoreError {
    Malformed,
    MissingQuestion,
    Backend,
}

/// Validated local projection, not another wire format. Input bytes are untouched.
#[derive(Debug, PartialEq, Eq)]
pub struct RecordedScore {
    ordinal: u8,
    probabilities: Vec<(String, u32)>,
    confidence: u32,
}

impl RecordedScore {
    /// Revalidate against the supplied caller-owned order, then confidence-route.
    /// Correlating that order with the original request remains caller-owned.
    pub fn select<'a>(
        &self,
        score: &Score<'a>,
        threshold: Probability,
    ) -> Route<ScoreSelection<'a>> {
        let Some(selected) = score.levels().get(usize::from(self.ordinal)) else {
            return Route::Escalate(Escalation::Malformed);
        };
        let distribution: Vec<_> = self
            .probabilities
            .iter()
            .map(|(k, v)| (k.as_str(), *v))
            .collect();
        score.select(
            Ok(ScoreAnswer {
                selected,
                distribution: &distribution,
                confidence: self.confidence,
            }),
            threshold,
        )
    }
}

/// Decode one named Score from exact existing host result bytes, validating the
/// full distribution through `Score::select` before returning any projection.
/// Other answers are structurally bounded but are not selected or policy-validated.
/// Unknown/missing envelope, usage and selected-answer fields are rejected.
pub fn decode_recorded_score(
    bytes: &[u8],
    question: &str,
    score: &Score<'_>,
) -> Result<RecordedScore, RecordedScoreError> {
    use RecordedScoreError::{Malformed, MissingQuestion};
    if bytes.len() > MAX_RECORD_BYTES || question.is_empty() || question.len() > 256 {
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
    let root = root.object()?;
    exact(root, &["answers", "usage"])?;
    let usage = root["usage"].object()?;
    exact(usage, &["cost_microunits", "input_tokens"])?;
    usage["cost_microunits"].uint()?;
    usage["input_tokens"].uint()?;
    let answers = root["answers"].object()?;
    if answers.is_empty()
        || answers.len() > 32
        || answers.keys().any(|k| k.is_empty() || k.len() > 256)
    {
        return Err(Malformed);
    }
    let answer = answers.get(question).ok_or(MissingQuestion)?.object()?;
    exact(answer, &["kind", "score", "probabilities", "confidence"])?;
    if answer["kind"].text()? != "score" {
        return Err(Malformed);
    }
    let ordinal = u8::try_from(answer["score"].uint()?).map_err(|_| Malformed)?;
    if usize::from(ordinal) >= score.levels().len() {
        return Err(Malformed);
    }
    let probabilities = answer["probabilities"].object()?;
    // Reject oversized/missing covers before allocating the local projection.
    if probabilities.len() != score.levels().len() {
        return Err(Malformed);
    }
    let probabilities = probabilities
        .iter()
        .map(|(label, value)| {
            let mass = u32::try_from(value.uint()?).map_err(|_| Malformed)?;
            Ok((label.clone(), mass))
        })
        .collect::<Result<Vec<_>, RecordedScoreError>>()?;
    let confidence = u32::try_from(answer["confidence"].uint()?).map_err(|_| Malformed)?;
    let recorded = RecordedScore {
        ordinal,
        probabilities,
        confidence,
    };
    if !matches!(
        recorded.select(score, Probability::new(0).unwrap()),
        Route::Ready(_)
    ) {
        return Err(Malformed);
    }
    Ok(recorded)
}

/// Offline decoder + existing Score policy composition. Missing records/questions,
/// malformed data and backend failures are errors, never low-confidence results.
/// The only successful escalation is the existing policy's LowConfidence.
pub fn route_recorded_score<'a>(
    record: Result<&[u8], AnswerError>,
    question: &str,
    score: &Score<'a>,
    threshold: Probability,
) -> Result<Route<ScoreSelection<'a>>, RecordedScoreError> {
    let bytes = record.map_err(|error| match error {
        AnswerError::Backend => RecordedScoreError::Backend,
        AnswerError::Malformed => RecordedScoreError::Malformed,
    })?;
    Ok(decode_recorded_score(bytes, question, score)?.select(score, threshold))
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
