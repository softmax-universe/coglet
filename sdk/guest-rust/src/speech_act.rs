//! Standalone L8 speech-act envelopes; not a new frozen router message or grant.
//!
//! The closed record is `{performative, correlation_id, sender, recipient, payload}`.
//! Identities are coglet IDs and correlation IDs follow `spec/conventions.md`.
//! Payload is an open text-key map in the common CBOR profile. Encoding is RFC
//! 8949 core deterministic CBOR (not length-first "canonical" ordering).
//! No routing, authorization, retries, conversation state machine, or L9/LLM
//! grounding is implied. Callers must bind identities to their authenticated
//! transport and enforce grants before acting on any envelope.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Maximum complete encoded envelope size, checked before decoding.
pub const MAX_ENVELOPE_BYTES: usize = 65_536;
/// Payload nesting depth; its root map has depth zero.
pub const MAX_PAYLOAD_DEPTH: usize = 16;
/// Total payload values, including the root map (map keys are bounded separately).
pub const MAX_PAYLOAD_VALUES: usize = 1024;
/// Maximum UTF-8 bytes in any payload text value.
pub const MAX_TEXT_BYTES: usize = 8192;
/// Maximum UTF-8 bytes in a payload map key.
pub const MAX_KEY_BYTES: usize = 128;

/// Exact, case-sensitive vocabulary. Unknown values never fall back to INFORM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Performative {
    Request,
    Agree,
    Refuse,
    Inform,
    Propose,
    Accept,
    Reject,
    CounterPropose,
    Query,
    Subscribe,
    Publish,
}

/// A pairwise coordination record, independent of frozen router wire enums.
/// Public fields allow construction; [`encode`] always validates all bounds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    pub performative: Performative,
    pub correlation_id: String,
    pub sender: String,
    pub recipient: String,
    pub payload: Map<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("speech-act envelope exceeds a size or nesting bound")]
    Bounds,
    #[error("invalid core deterministic CBOR")]
    InvalidCbor,
    #[error("invalid speech-act envelope schema or identity")]
    InvalidEnvelope,
    #[error("unknown speech-act performative")]
    UnknownPerformative,
}

fn hex_id(id: &str, len: usize) -> bool {
    id.len() == len
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn coglet_id(id: &str) -> bool {
    id.strip_prefix("coglet:").is_some_and(|s| hex_id(s, 64))
}

// Preflight before serialization/cloning: even a caller-built oversized value
// cannot cause an unbounded encoder allocation or recursion. The byte budget is
// a lower bound on encoded size; the final exact encoded size is checked too.
fn payload_value(
    value: &Value,
    depth: usize,
    values: &mut usize,
    bytes: &mut usize,
) -> Result<(), Error> {
    if depth > MAX_PAYLOAD_DEPTH || *values == 0 {
        return Err(Error::Bounds);
    }
    *values -= 1;
    let mut charge = |n: usize| {
        *bytes = bytes.checked_sub(n).ok_or(Error::Bounds)?;
        Ok(())
    };
    charge(1)?;
    match value {
        Value::String(s) => {
            if s.len() > MAX_TEXT_BYTES {
                return Err(Error::Bounds);
            }
            charge(s.len())?;
        }
        Value::Array(a) => {
            for v in a {
                payload_value(v, depth + 1, values, bytes)?;
            }
        }
        Value::Object(m) => {
            for (k, v) in m {
                if k.len() > MAX_KEY_BYTES {
                    return Err(Error::Bounds);
                }
                *bytes = bytes.checked_sub(k.len() + 1).ok_or(Error::Bounds)?;
                payload_value(v, depth + 1, values, bytes)?;
            }
        }
        Value::Number(n) if n.as_u64().is_none() && n.as_i64().is_none() => {
            return Err(Error::InvalidEnvelope);
        }
        _ => {}
    }
    Ok(())
}

fn validate(envelope: &Envelope) -> Result<(), Error> {
    if !hex_id(&envelope.correlation_id, 32)
        || !coglet_id(&envelope.sender)
        || !coglet_id(&envelope.recipient)
    {
        return Err(Error::InvalidEnvelope);
    }
    // Walk by reference rather than clone the root payload map.
    let mut values = MAX_PAYLOAD_VALUES - 1;
    let mut bytes = MAX_ENVELOPE_BYTES - 1;
    for (k, v) in &envelope.payload {
        if k.len() > MAX_KEY_BYTES {
            return Err(Error::Bounds);
        }
        bytes = bytes.checked_sub(k.len() + 1).ok_or(Error::Bounds)?;
        payload_value(v, 1, &mut values, &mut bytes)?;
    }
    Ok(())
}

/// Validate and encode exactly one envelope, without changing frozen messages.
pub fn encode(envelope: &Envelope) -> Result<Vec<u8>, Error> {
    validate(envelope)?;
    let value = serde_json::to_value(envelope).map_err(|_| Error::InvalidEnvelope)?;
    let bytes = wire::encode(&value).map_err(|_| Error::InvalidEnvelope)?;
    if bytes.len() > MAX_ENVELOPE_BYTES {
        return Err(Error::Bounds);
    }
    Ok(bytes)
}

/// Decode exactly one canonical envelope. Unknown fields/performatives, duplicate
/// keys, trailing bytes, nonshortest encodings and non-profile values are refused.
pub fn decode(bytes: &[u8]) -> Result<Envelope, Error> {
    if bytes.len() > MAX_ENVELOPE_BYTES {
        return Err(Error::Bounds);
    }
    let value = wire::decode(bytes).map_err(|_| Error::InvalidCbor)?;
    let performative = value
        .get("performative")
        .and_then(Value::as_str)
        .ok_or(Error::InvalidEnvelope)?;
    serde_json::from_value::<Performative>(Value::String(performative.to_owned()))
        .map_err(|_| Error::UnknownPerformative)?;
    let envelope: Envelope = serde_json::from_value(value).map_err(|_| Error::InvalidEnvelope)?;
    validate(&envelope)?;
    Ok(envelope)
}

mod wire {
    use super::{Error, Value};
    // Generic serde bridges expose serde_json's private Number map when another
    // workspace member enables arbitrary_precision. Interpret JSON variants directly
    // so feature unification cannot change wire bytes or signature validation.
    fn profile(value: &Value) -> Result<coglet_types::Value, Error> {
        fn convert(value: &Value, depth: usize) -> Result<coglet_types::Value, Error> {
            use coglet_types::Value as Cbor;
            if depth > coglet_types::MAX_DEPTH {
                return Err(Error::InvalidEnvelope);
            }
            Ok(match value {
                Value::Null => Cbor::Null,
                Value::Bool(v) => Cbor::Bool(*v),
                Value::String(v) => Cbor::Text(v.clone()),
                Value::Number(v) => {
                    if let Some(v) = v.as_u64() {
                        Cbor::Integer(v.into())
                    } else if let Some(v) = v.as_i64() {
                        Cbor::Integer(v.into())
                    } else {
                        return Err(Error::InvalidEnvelope);
                    }
                }
                Value::Array(v) => Cbor::Array(
                    v.iter()
                        .map(|v| convert(v, depth + 1))
                        .collect::<Result<_, _>>()?,
                ),
                Value::Object(v) => Cbor::Map(
                    v.iter()
                        .map(|(k, v)| Ok((Cbor::Text(k.clone()), convert(v, depth + 1)?)))
                        .collect::<Result<_, Error>>()?,
                ),
            })
        }
        convert(value, 0)
    }

    pub fn encode(value: &Value) -> Result<Vec<u8>, Error> {
        coglet_types::encode_profile(&profile(value)?).map_err(|_| Error::InvalidEnvelope)
    }

    pub fn decode(bytes: &[u8]) -> Result<Value, Error> {
        coglet_types::decode_profile(bytes)
            .map_err(|_| Error::InvalidEnvelope)?
            .deserialized()
            .map_err(|_| Error::InvalidEnvelope)
    }
}
