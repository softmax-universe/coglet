//! Bounded, exact ABI 1.2 inbox consumption, not an authority or retry API.
//! Propagate errors from the handler so the transactional filesystem and all
//! staged effects roll back together. One consumer owns this cursor; mixed
//! inbox traffic must be dispatched separately, never silently skipped here.
use crate::{Context, Event, Host, HostError, ReadRequest};
use coglet_types::Value as Profile;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const CURSOR_PATH: &str = "/data/read_reply_cursor.cbor";
pub const MAX_LINE_BYTES: usize = 1024 * 1024;
const CHUNK: usize = 4096;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    pub index: u64,
    pub offset: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    Positive {
        snapshot: u64,
        value: BTreeMap<String, Profile>,
    },
    /// Sanitized and nonretryable; never resample a negative result.
    Negative { code: String },
}

fn invalid<T>(_: T) -> HostError {
    HostError::InvalidArgument
}
fn profile<T: Serialize>(value: &T) -> Result<Profile, HostError> {
    Profile::serialized(value).map_err(invalid)
}
fn validate(rule: &str, value: &Profile) -> Result<(), HostError> {
    coglet_types::validate(rule, value).map_err(invalid)
}

impl Cursor {
    pub fn load<H: Host>(ctx: &mut Context<'_, H>) -> Result<Self, HostError> {
        let Some(bytes) = ctx.read_file_range(CURSOR_PATH, 0, 129)? else {
            return Ok(Self::default());
        };
        if bytes.len() > 128 {
            return Err(HostError::ResourceExhausted);
        }
        let value = coglet_types::decode_profile(&bytes).map_err(invalid)?;
        let cursor: Self = value.deserialized().map_err(invalid)?;
        if coglet_types::encode_profile(&profile(&cursor)?).map_err(invalid)? != bytes {
            return Err(HostError::InvalidArgument);
        }
        Ok(cursor)
    }

    /// Bind the next announced message to a retained original request. `owner`
    /// comes from installed application configuration, not from inbox discovery.
    /// This checks data identity only; runtime admission still owns authority.
    pub fn consume<H: Host>(
        &mut self,
        ctx: &mut Context<'_, H>,
        wake: &Event,
        owner: &str,
        request: &ReadRequest,
    ) -> Result<Reply, HostError> {
        request.encode().map_err(invalid)?;
        let wake_value = profile(wake)?;
        validate("surface02::s02-event", &wake_value)?;
        let wake_json: Value = wake_value.deserialized().map_err(invalid)?;
        if wake.kind != "runtime.inbox"
            || wake.source != owner
            || wake.correlation_id != request.correlation_id
            || wake_json["payload"]["index"].as_u64() != Some(self.index)
            || wake.payload.len() != 2
        {
            return Err(HostError::InvalidArgument);
        }
        let mut line = Vec::new();
        loop {
            let offset = self
                .offset
                .checked_add(line.len() as u64)
                .ok_or(HostError::ResourceExhausted)?;
            let bytes = ctx
                .read_file_range("/data/inbox.jsonl", offset, CHUNK)?
                .ok_or(HostError::InvalidArgument)?;
            if bytes.is_empty() || bytes.len() > CHUNK {
                return Err(HostError::InvalidArgument);
            }
            let end = bytes.iter().position(|b| *b == b'\n');
            let count = end.unwrap_or(bytes.len());
            if line.len() + count > MAX_LINE_BYTES {
                return Err(HostError::ResourceExhausted);
            }
            line.extend_from_slice(&bytes[..count]);
            if end.is_some() {
                break;
            }
        }
        let message: Value = serde_json::from_slice(&line).map_err(invalid)?;
        // Re-serialization rejects duplicate keys, floats, noncanonical escaping,
        // whitespace and ordering; Profile validation retains full u64/i64 data.
        if serde_json::to_vec(&message).map_err(invalid)? != line {
            return Err(HostError::InvalidArgument);
        }
        let typed = profile(&message)?;
        validate("surface02::s02-inbox-message", &typed)?;
        let event = &message["event"];
        let payload = profile(&event["payload"])?;
        validate("guest_read12::read12-reply", &payload)?;
        let identity = coglet_types::encode_profile(&profile(&serde_json::json!([
            "runtime.read_reply",
            owner,
            request.id
        ]))?)
        .map_err(invalid)?;
        let id: String = Sha256::digest(identity)[..16]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if message["index"].as_u64() != Some(self.index)
            || message["id"] != id
            || wake_json["payload"]["id"] != id
            || message["sender"] != owner
            || event["source"] != owner
            || event["kind"] != "runtime.read_reply"
            || event["correlation_id"] != request.correlation_id
            || event["payload"]["id"] != request.id
        {
            return Err(HostError::InvalidArgument);
        }
        let reply = if event["payload"]["ok"] == true {
            Reply::Positive {
                snapshot: event["payload"]["snapshot"]
                    .as_u64()
                    .ok_or(HostError::InvalidArgument)?,
                value: profile(&event["payload"]["value"])?
                    .deserialized()
                    .map_err(invalid)?,
            }
        } else {
            Reply::Negative {
                code: event["payload"]["error"]["code"]
                    .as_str()
                    .ok_or(HostError::InvalidArgument)?
                    .into(),
            }
        };
        let next = Self {
            index: self
                .index
                .checked_add(1)
                .ok_or(HostError::ResourceExhausted)?,
            offset: self
                .offset
                .checked_add(line.len() as u64 + 1)
                .ok_or(HostError::ResourceExhausted)?,
        };
        let bytes = coglet_types::encode_profile(&profile(&next)?).map_err(invalid)?;
        ctx.write_file(CURSOR_PATH, &bytes)?;
        *self = next;
        Ok(reply)
    }
}
