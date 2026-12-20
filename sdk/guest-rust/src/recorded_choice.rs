//! Opt-in adapter for the existing host `coglet-llm::decide::Journal`
//! `replay_bytes` result representation (see `crates/coglet-llm/src/decide.rs`).
//!
//! This adapter handles a **single-question Choice recording**. The named answer
//! must be the only answer; batched results are refused, not silently projected.
//! It consumes recorded JSON bytes, not provider responses or a new wire protocol.
//! Host recordings already use integer millionths: there is no float conversion,
//! normalization, tolerance, clamping or quantization here. In particular, rounded
//! mass that does not sum to exactly 1_000_000 is refused.
//!
//! No I/O, callbacks, retries or effects occur. A recording and caller-owned menu
//! confer no authority; retain grant, freshness, legality and effect checks.
//! Fixtures are offline tests, not evidence of provider behavior.
#![doc = include_str!("../RECORDED_CHOICE.md")]

use crate::decision::{AnswerError, ChoiceAnswer, LegalMenu, Probability, Selection};
use serde::{Deserialize, Deserializer, de};
use std::{collections::BTreeMap, fmt, marker::PhantomData};

// Match the host journal's existing record limit, before parsing/allocating.
const MAX_RECORD_BYTES: usize = 1_048_576;

// Deserialize object entries without serde_json::Value's duplicate-key overwrite.
// This applies to both named answers and the complete probability distribution.
fn unique_map<'de, D, V>(deserializer: D) -> Result<BTreeMap<String, V>, D::Error>
where
    D: Deserializer<'de>,
    V: Deserialize<'de>,
{
    struct Unique<V>(PhantomData<V>);
    impl<'de, V: Deserialize<'de>> de::Visitor<'de> for Unique<V> {
        type Value = BTreeMap<String, V>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an object with unique keys")
        }
        fn visit_map<M: de::MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut entries = BTreeMap::new();
            while let Some((key, value)) = map.next_entry::<String, V>()? {
                if entries.insert(key, value).is_some() {
                    return Err(de::Error::custom("duplicate key"));
                }
            }
            Ok(entries)
        }
    }
    deserializer.deserialize_map(Unique(PhantomData))
}

// Derived structs accept positional sequences by default. Host recordings use
// named objects only, including at the root, answer and usage boundaries.
struct Object<T>(T);
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> de::Visitor<'de> for ObjectVisitor<T> {
            type Value = Object<T>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a named object")
            }
            fn visit_map<M: de::MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(de::value::MapAccessDeserializer::new(map)).map(Object)
            }
        }
        deserializer.deserialize_map(ObjectVisitor(PhantomData))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recording {
    #[serde(deserialize_with = "unique_map")]
    answers: BTreeMap<String, Object<RecordedAnswer>>,
    // Required host result metadata, validated but never interpreted as authority.
    usage: Object<Usage>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Usage {
    input_tokens: u64,
    cost_microunits: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordedAnswer {
    kind: String,
    choice: String,
    #[serde(deserialize_with = "unique_map")]
    probabilities: BTreeMap<String, u32>,
    confidence: u32,
}

/// Opt-in recorded Choice routing for the SDK's shared legal-menu type.
/// Import this trait to enable method syntax on `LegalMenu`.
pub trait RecordedChoiceMenu<'a, T> {
    /// Select from existing host recording bytes without I/O or effects.
    fn select_recorded_choice(
        &self,
        question: &str,
        recorded: Result<&[u8], AnswerError>,
        threshold: Probability,
    ) -> Selection<'a, T>;
}

impl<'a, T> RecordedChoiceMenu<'a, T> for LegalMenu<'a, T> {
    /// Route a complete single-question host Choice recording to the original
    /// caller-owned candidate. `question` must match the original question name
    /// (1..=256 UTF-8 bytes). Errors and low confidence explicitly escalate;
    /// there is no first/default candidate and no automatic fallback execution.
    ///
    /// Pass backend failure as `Err(AnswerError::Backend)` without private error
    /// text. Missing/undecodable recordings use `Err(AnswerError::Malformed)`.
    /// Threshold equality succeeds. Selected choice need not be the argmax:
    /// the existing host validator does not impose that restriction.
    fn select_recorded_choice(
        &self,
        question: &str,
        recorded: Result<&[u8], AnswerError>,
        threshold: Probability,
    ) -> Selection<'a, T> {
        let decode = || {
            let bytes = recorded?;
            if question.is_empty() || question.len() > 256 || bytes.len() > MAX_RECORD_BYTES {
                return Err(AnswerError::Malformed);
            }
            let Object(recording): Object<Recording> =
                serde_json::from_slice(bytes).map_err(|_| AnswerError::Malformed)?;
            if recording.answers.len() != 1 {
                return Err(AnswerError::Malformed);
            }
            // Reading the required metadata has no routing or spend effects.
            let _usage = (
                recording.usage.0.input_tokens,
                recording.usage.0.cost_microunits,
            );
            let (name, Object(answer)) = recording.answers.into_iter().next().unwrap();
            if name != question || answer.kind != "choice" {
                return Err(AnswerError::Malformed);
            }
            Ok(answer)
        };
        let answer = match decode() {
            Ok(answer) => answer,
            Err(error) => return self.select(Err(error), threshold),
        };
        let probabilities: Vec<_> = answer
            .probabilities
            .iter()
            .map(|(label, mass)| (label.as_str(), *mass))
            .collect();
        // Reuse the SDK validator for exact menu coverage, mass, range,
        // confidence, membership and routing; never reconstruct the candidate.
        self.select(
            Ok(ChoiceAnswer {
                choice: &answer.choice,
                confidence: answer.confidence,
                probabilities: &probabilities,
            }),
            threshold,
        )
    }
}
