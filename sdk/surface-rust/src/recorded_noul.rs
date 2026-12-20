//! Opt-in projection of existing host `Journal::replay_bytes` results.
//!
//! No request ID is present in these bytes. The caller must correlate the original
//! request and retain freshness, legality, grant and effect checks. This decoder
//! does not authenticate a recording or call a backend. See `RECORDED_NOUL.md`.
//!
//! The executable offline example is included directly from that document.
#![doc = include_str!("../RECORDED_NOUL.md")]

use crate::decision::{AnswerError, Probability};
use crate::noul_screen::{Screen, screen_noul};
use serde::de::{self, Deserialize, Deserializer, MapAccess, Visitor};
use std::collections::BTreeMap;
use std::fmt;

/// Same byte ceiling as the host journal. Checked before UTF-8/JSON parsing.
pub const MAX_RECORD_BYTES: usize = 1_048_576;
/// Host request limit; checked while reading keys, before reading each answer.
pub const MAX_ANSWERS: usize = 32;

/// An immutable view retaining the exact original bytes and selected integer.
/// This is a local projection, not a new wire record or authenticated binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordedNoul<'a> {
    bytes: &'a [u8],
    p_true: u32,
}

impl<'a> RecordedNoul<'a> {
    pub fn original_bytes(self) -> &'a [u8] {
        self.bytes
    }

    pub fn p_true(self) -> u32 {
        self.p_true
    }

    /// Existing raw P(true) policy, including inclusive threshold and tie behavior.
    pub fn screen(self, threshold: Probability) -> Screen {
        screen_noul(Ok(self.p_true), threshold)
    }
}

/// Decode a named Noul from the existing host result object (`answers`, `usage`).
///
/// Backend failures have no successful host result bytes: callers supply
/// `Err(AnswerError::Backend)` explicitly. All decode failures return Malformed,
/// with no partial selected result. Other answers are structurally validated,
/// but only the caller can check them against their original questions.
/// Byte/string/container limits precede allocation-heavy deserialization. All
/// fields and map keys must be unique; trailing JSON/bytes are refused.
pub fn decode_noul<'a>(
    recorded: Result<&'a [u8], AnswerError>,
    question: &str,
) -> Result<RecordedNoul<'a>, AnswerError> {
    let bytes = recorded?;
    if question.is_empty() || question.len() > 256 || !preflight(bytes) {
        return Err(AnswerError::Malformed);
    }
    let result: HostResult = serde_json::from_slice(bytes).map_err(|_| AnswerError::Malformed)?;
    if result.answers.0.is_empty() {
        return Err(AnswerError::Malformed);
    }
    // All numeric domains are validated, not merely the selected scalar.
    for answer in result.answers.0.values() {
        answer.validate()?;
    }
    match result.answers.0.get(question) {
        Some(HostAnswer::Noul { noul }) => Ok(RecordedNoul {
            bytes,
            p_true: *noul,
        }),
        _ => Err(AnswerError::Malformed),
    }
}

/// Decode and apply the existing policy in one call. Never executes a recommendation.
pub fn screen_recorded_noul(
    recorded: Result<&[u8], AnswerError>,
    question: &str,
    threshold: Probability,
) -> Screen {
    screen_noul(
        decode_noul(recorded, question).map(RecordedNoul::p_true),
        threshold,
    )
}

// Bound syntax scanning before serde allocates strings/maps. Host results have
// at most 67 objects (root, answers, usage, 32 answers and 32 distributions),
// no arrays, and depth <= 4. A JSON escape uses at most six bytes per label byte.
fn preflight(bytes: &[u8]) -> bool {
    if bytes.len() > MAX_RECORD_BYTES || std::str::from_utf8(bytes).is_err() {
        return false;
    }
    let (mut objects, mut depth, mut string_start) = (0usize, 0usize, None);
    let mut escaped = false;
    for (i, byte) in bytes.iter().copied().enumerate() {
        if let Some(start) = string_start {
            if i - start > 6 * 1024 {
                return false;
            }
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                string_start = None;
            }
            continue;
        }
        match byte {
            b'"' => string_start = Some(i + 1),
            b'{' => {
                objects += 1;
                depth += 1;
                if objects > 67 || depth > 4 {
                    return false;
                }
            }
            b'}' => {
                let Some(remaining) = depth.checked_sub(1) else {
                    return false;
                };
                depth = remaining;
            }
            b'[' | b']' => return false,
            _ => {}
        }
    }
    depth == 0 && string_start.is_none()
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct HostResult {
    answers: LimitedMap<HostAnswer, MAX_ANSWERS, 256>,
    // Validate usage even though the screen neither spends nor returns it.
    #[serde(rename = "usage")]
    _usage: Usage,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Usage {
    #[serde(rename = "input_tokens")]
    _input_tokens: u64,
    #[serde(rename = "cost_microunits")]
    _cost_microunits: u64,
}

#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum HostAnswer {
    Noul {
        noul: u32,
    },
    Choice {
        choice: String,
        probabilities: LimitedMap<u32, 255, 1024>,
        confidence: u32,
    },
    Score {
        score: u8,
        probabilities: LimitedMap<u32, 255, 1024>,
        confidence: u32,
    },
}

impl HostAnswer {
    fn validate(&self) -> Result<(), AnswerError> {
        let malformed = || AnswerError::Malformed;
        match self {
            Self::Noul { noul } => Probability::new(*noul).map(|_| ()).map_err(|_| malformed()),
            Self::Choice {
                choice,
                probabilities,
                confidence,
            } => {
                validate_distribution(probabilities, *confidence)?;
                if choice.is_empty() || choice.len() > 1024 || !probabilities.0.contains_key(choice)
                {
                    return Err(malformed());
                }
                Ok(())
            }
            Self::Score {
                score,
                probabilities,
                confidence,
            } => {
                validate_distribution(probabilities, *confidence)?;
                if usize::from(*score) >= probabilities.0.len() {
                    return Err(malformed());
                }
                Ok(())
            }
        }
    }
}

fn validate_distribution(
    probabilities: &LimitedMap<u32, 255, 1024>,
    confidence: u32,
) -> Result<(), AnswerError> {
    if probabilities.0.len() < 2
        || Probability::new(confidence).is_err()
        || probabilities
            .0
            .values()
            .any(|p| Probability::new(*p).is_err())
        || probabilities.0.values().map(|p| u64::from(*p)).sum::<u64>() != 1_000_000
    {
        return Err(AnswerError::Malformed);
    }
    Ok(())
}

// Unlike serde_json::Value/BTreeMap's default decoding, never overwrite a key.
struct LimitedMap<T, const COUNT: usize, const LABEL: usize>(BTreeMap<String, T>);
impl<'de, T: Deserialize<'de>, const COUNT: usize, const LABEL: usize> Deserialize<'de>
    for LimitedMap<T, COUNT, LABEL>
{
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MapVisitor<T, const COUNT: usize, const LABEL: usize>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>, const COUNT: usize, const LABEL: usize> Visitor<'de>
            for MapVisitor<T, COUNT, LABEL>
        {
            type Value = LimitedMap<T, COUNT, LABEL>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a bounded object with unique nonempty labels")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut values = BTreeMap::new();
                while let Some(key) = map.next_key::<String>()? {
                    if values.len() == COUNT
                        || key.is_empty()
                        || key.len() > LABEL
                        || values.contains_key(&key)
                    {
                        return Err(de::Error::custom("invalid recorded object"));
                    }
                    values.insert(key, map.next_value()?);
                }
                Ok(LimitedMap(values))
            }
        }
        deserializer.deserialize_map(MapVisitor::<T, COUNT, LABEL>(std::marker::PhantomData))
    }
}
