//! Compact explicit state: one deterministic slot of at most 4 KiB, owned by the
//! calling coglet and injected verbatim into every LLM request that opts in.
//!
//! The slot is a text-keyed map of profile values (no floats, bytes or tags),
//! stored as deterministic CBOR at the single fixed path [`PATH`]. The path is a
//! constant, never caller-supplied, so the guest can only ever reach its own
//! slot through the host's restricted `/data` mount. The cap applies to the
//! canonical encoding. Over-cap writes are refused and leave both the in-memory
//! state and the stored slot untouched. The prompt carries every canonical byte
//! as lowercase hex.
use crate::{Context, Host, HostError};
use coglet_types::{LlmRequest, Value};
use std::{collections::BTreeMap, fmt::Write};

/// Maximum canonical encoded size of the slot, in bytes.
pub const MAX_BYTES: usize = 4096;
/// The only path this module reads or writes.
pub const PATH: &str = "/data/explicit_state.cbor";
/// Maximum UTF-8 length of a state key.
pub const MAX_KEY_BYTES: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateError {
    /// The canonical encoding would exceed (or the stored slot exceeds) [`MAX_BYTES`].
    TooLarge {
        len: usize,
    },
    /// Bad key, non-profile value, or a stored slot that is not canonical state.
    Invalid(String),
    /// The input is neither text `prompt` nor text `system` and `user`.
    IncompatibleInput,
    Host(HostError),
}
impl From<HostError> for StateError {
    fn from(error: HostError) -> Self {
        Self::Host(error)
    }
}
type Result<T> = std::result::Result<T, StateError>;

/// The slot contents. Keys sort deterministically; encoding is canonical CBOR.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExplicitState {
    entries: BTreeMap<String, Value>,
}

fn invalid(message: impl Into<String>) -> StateError {
    StateError::Invalid(message.into())
}
fn encode(entries: &BTreeMap<String, Value>) -> Result<Vec<u8>> {
    let map = Value::Map(
        entries
            .iter()
            .map(|(k, v)| (Value::Text(k.clone()), v.clone()))
            .collect(),
    );
    let bytes = coglet_types::encode_profile(&map).map_err(invalid)?;
    if bytes.len() > MAX_BYTES {
        return Err(StateError::TooLarge { len: bytes.len() });
    }
    Ok(bytes)
}

impl ExplicitState {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries.get(key)
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn iter(&self) -> impl Iterator<Item = (&String, &Value)> {
        self.entries.iter()
    }
    /// Set one entry. A refused write leaves the state unchanged.
    pub fn set(&mut self, key: &str, value: Value) -> Result<()> {
        if key.is_empty() || key.len() > MAX_KEY_BYTES {
            return Err(invalid("key must be 1..=128 bytes"));
        }
        let mut next = self.entries.clone();
        next.insert(key.to_owned(), value);
        encode(&next)?;
        self.entries = next;
        Ok(())
    }
    /// Remove one entry, returning it. Removal can only shrink the encoding.
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        self.entries.remove(key)
    }
    /// Deterministic canonical encoding, refusing anything over [`MAX_BYTES`].
    pub fn canonical(&self) -> Result<Vec<u8>> {
        encode(&self.entries)
    }
    /// Parse a stored slot. Oversized, non-canonical or malformed bytes fail
    /// closed; they are never truncated or repaired.
    pub fn from_canonical(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_BYTES {
            return Err(StateError::TooLarge { len: bytes.len() });
        }
        let Value::Map(pairs) = coglet_types::decode_profile(bytes).map_err(invalid)? else {
            return Err(invalid("slot is not a map"));
        };
        let mut entries = BTreeMap::new();
        for (key, value) in pairs {
            let Value::Text(key) = key else {
                return Err(invalid("non-text key"));
            };
            if key.is_empty() || key.len() > MAX_KEY_BYTES {
                return Err(invalid("key must be 1..=128 bytes"));
            }
            entries.insert(key, value);
        }
        Ok(Self { entries })
    }
    /// Append a delimited lowercase hex copy of the canonical CBOR to the
    /// provider's user text. The provider counts the entire suffix as prompt
    /// text. Keeping it flat preserves states at the CBOR nesting limit.
    pub fn inject(&self, request: &mut LlmRequest) -> Result<()> {
        let bytes = self.canonical()?;
        let key = match request.input.len() {
            1 => "prompt",
            2 if matches!(request.input.get("system"), Some(Value::Text(_))) => "user",
            _ => return Err(StateError::IncompatibleInput),
        };
        let Some(Value::Text(prompt)) = request.input.get_mut(key) else {
            return Err(StateError::IncompatibleInput);
        };
        prompt.push_str("\n<explicit_state encoding=\"cbor-hex\">");
        for byte in bytes {
            write!(prompt, "{byte:02x}").expect("writing to a String cannot fail");
        }
        prompt.push_str("</explicit_state>");
        Ok(())
    }
}

impl<H: Host> Context<'_, H> {
    /// Load this coglet's slot; an absent slot is the empty state.
    pub fn load_explicit_state(&mut self) -> Result<ExplicitState> {
        // One byte past the cap proves oversize without an unbounded read.
        match self.read_file_range(PATH, 0, MAX_BYTES + 1)? {
            None => Ok(ExplicitState::new()),
            Some(bytes) => ExplicitState::from_canonical(&bytes),
        }
    }
    /// Persist the slot. Over-cap state is refused before any host call, so the
    /// previously stored slot survives. Success means staged, like any file write.
    pub fn save_explicit_state(&mut self, state: &ExplicitState) -> Result<()> {
        let bytes = state.canonical()?;
        self.write_file(PATH, &bytes)?;
        Ok(())
    }
    /// Stage an LLM request with the stored slot injected verbatim.
    pub fn llm_with_explicit_state(&mut self, request: &mut LlmRequest) -> Result<()> {
        let mut staged = request.clone();
        self.load_explicit_state()?.inject(&mut staged)?;
        self.llm(&staged)?;
        *request = staged;
        Ok(())
    }
}
