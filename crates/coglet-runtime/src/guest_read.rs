//! Private ABI 1.2 custody shared by execution and journal reconstruction.
use crate::{ContractProfile, Result, cbor, digest, validate};
use coglet_types::staged_read::{PROFILE, Request};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const VERSION: &str = "1.2";
pub(crate) const REPLY: &str = "runtime.read_reply";
pub(crate) const MAX_PENDING: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SourcePin {
    pub surface: String,
    pub epoch: u64,
    pub revision: u64,
    pub coglet: String,
    pub operations: BTreeSet<String>,
    pub resources: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Source {
    pub pin: SourcePin,
    pub expires: u64,
    pub reads: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Context {
    pub profile: String,
    pub code_hash: String,
    pub manifest_hash: String,
    pub installed_revision: String,
    pub sources: BTreeMap<String, Source>,
}

impl Context {
    pub fn parse(value: &Value, owner: &Value, now: u64) -> Result<Self> {
        let context: Self =
            serde_json::from_value(value.clone()).map_err(|_| "invalid guest read context")?;
        if context.profile != PROFILE
            || context.sources.is_empty()
            || context.sources.len() > MAX_PENDING
        {
            return Err("invalid guest read profile or sources".into());
        }
        for pin in [
            &context.code_hash,
            &context.manifest_hash,
            &context.installed_revision,
        ] {
            validate("hash", &json!(pin))?;
        }
        for (surface, source) in &context.sources {
            validate("surface-id", &json!(surface))?;
            if surface != &source.pin.surface
                || owner != &source.pin.coglet
                || source.pin.epoch == 0
                || source.expires <= now
                || !source.reads.is_subset(&source.pin.operations)
            {
                return Err("invalid guest read source pin".into());
            }
        }
        // Set deserialization must not erase duplicate or unordered entries.
        if json!(context) != *value {
            return Err("noncanonical guest read context".into());
        }
        Ok(context)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pending {
    pub raw: String,
    pub source: Source,
    pub code_hash: String,
    pub manifest_hash: String,
    pub installed_revision: String,
}

impl Pending {
    pub fn request(&self) -> Result<Request> {
        let bytes = hex::decode(&self.raw).map_err(|_| "invalid retained read request")?;
        if hex::encode(&bytes) != self.raw {
            return Err("noncanonical retained read request".into());
        }
        Request::decode(&bytes)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Ledger {
    pub ids: BTreeSet<String>,
    pub pending: BTreeMap<String, Pending>,
}

impl Ledger {
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty() && self.pending.is_empty()
    }

    pub fn validate(&self, owner: &Value) -> Result<()> {
        if self.pending.len() > MAX_PENDING {
            return Err("guest read pending limit exceeded".into());
        }
        for id in &self.ids {
            validate("correlation-id", &json!(id))?;
        }
        for (id, pending) in &self.pending {
            let request = pending.request()?;
            validate("hash", &json!(pending.code_hash))?;
            validate("hash", &json!(pending.manifest_hash))?;
            validate("hash", &json!(pending.installed_revision))?;
            if &request.id != id
                || !self.ids.contains(id)
                || pending.source.pin.surface != request.surface
                || owner != &pending.source.pin.coglet
                || pending.source.pin.epoch == 0
                || pending.source.expires == 0
                || !pending
                    .source
                    .reads
                    .is_subset(&pending.source.pin.operations)
                || !pending.source.reads.contains(&request.capability)
            {
                return Err("invalid pending guest read".into());
            }
        }
        Ok(())
    }
}

pub(crate) fn selected(manifest: &Value) -> bool {
    manifest["version"] == VERSION
}

pub(crate) fn manifest(profile: ContractProfile, value: &Value) -> Result<()> {
    let mut base = value.clone();
    if base
        .as_object_mut()
        .and_then(|map| map.remove("execution_profile"))
        != Some(json!(PROFILE))
    {
        return Err("ABI 1.2 requires explicit guest-read-1.2 execution profile".into());
    }
    base["version"] = json!("1.0");
    profile.validate("manifest", &base)
}

pub(crate) fn record(profile: ContractProfile, rule: &str, value: &Value) -> Result<()> {
    if value["version"] != VERSION {
        return profile.validate(rule, value);
    }
    let mut base = value.clone();
    base["version"] = json!("1.0");
    if rule == "step-record" {
        Context::parse(
            &value["read_context"],
            &value["coglet"],
            value["logical_time"]
                .as_u64()
                .ok_or("missing logical time")?,
        )?;
        let map = base.as_object_mut().ok_or("invalid step record")?;
        map.remove("read_context");
        let calls = map
            .get_mut("calls")
            .and_then(Value::as_array_mut)
            .ok_or("missing calls")?;
        for call in calls.iter().filter(|call| call["op"] == "read") {
            validate_call(call)?;
        }
        calls.retain(|call| call["op"] != "read");
    }
    profile.validate(rule, &base)
}

pub(crate) fn validate_call(call: &Value) -> Result<()> {
    let result = call["result"]
        .as_u64()
        .filter(|v| *v <= 4)
        .ok_or("invalid read return code")?;
    if *call == json!({"op":"read","result":1}) {
        return Ok(());
    }
    let raw = call["argument_hex"]
        .as_str()
        .ok_or("missing read call argument")?;
    if result == 1 || *call != json!({"op":"read","argument_hex":raw,"result":result}) {
        return Err("invalid read call".into());
    }
    Request::decode(&hex::decode(raw).map_err(|_| "invalid read call bytes")?)?;
    Ok(())
}

pub(crate) fn inbox_identity(owner: &Value, id: &str) -> Result<String> {
    Ok(digest(&cbor(&json!([REPLY, owner, id]))?)[..32].to_owned())
}

pub(crate) fn validate_reply(payload: &Value) -> Result<()> {
    let id = &payload["id"];
    validate("correlation-id", id)?;
    if payload["ok"] == true {
        validate("profile-map", &payload["value"])?;
        let snapshot = payload["snapshot"]
            .as_u64()
            .ok_or("missing read snapshot")?;
        if *payload == json!({"id":id,"ok":true,"snapshot":snapshot,"value":payload["value"]}) {
            return Ok(());
        }
    } else if let Some(code) = payload["error"]["code"].as_str()
        && matches!(
            code,
            "permission_denied" | "deadline_exceeded" | "unavailable" | "invalid_argument"
        )
        && *payload == failure(id, code)
    {
        return Ok(());
    }
    Err("invalid guest read terminal payload".into())
}

pub(crate) fn failure(id: &Value, code: &str) -> Value {
    json!({"id":id,"ok":false,"error":{"code":code,"message":"Guest read unavailable","retryable":false}})
}

/// The native envelope already prepared by the authenticated SurfaceSession.
/// Its existence is a conservative exposure fence, even if transport writes
/// were interrupted before sending their first byte.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Attempt {
    pub frame: String,
    pub sent_at: u64,
    /// Original surface-clock sample paired with `sent_at`, never resampled on recovery.
    pub surface_at: u64,
    pub wire_profile: ContractProfile,
}

impl Attempt {
    pub fn validate(&self, pending: &Pending) -> Result<()> {
        let request = pending.request()?;
        let frame = hex::decode(&self.frame).map_err(|_| "invalid retained guest read frame")?;
        if hex::encode(&frame) != self.frame {
            return Err("noncanonical retained guest read frame".into());
        }
        let message: Value =
            crate::profile_codec::decode(self.wire_profile.rule("surface-message"), &frame)?
                .deserialized()
                .map_err(|_| "invalid retained guest read envelope")?;
        let body = &message["body"];
        let args = request_args(&request)?;
        let remaining = request
            .deadline
            .min(pending.source.expires)
            .checked_sub(self.sent_at)
            .filter(|remaining| *remaining > 0 && *remaining <= 60_000_000)
            .ok_or("invalid retained guest read cutoff")?;
        let mapped_deadline = self
            .surface_at
            .checked_add(remaining)
            .ok_or("retained guest read deadline overflow")?;
        if message["type"] != "read"
            || body["deadline"] != mapped_deadline
            || body["coglet"] != pending.source.pin.coglet
            || body["capability"] != request.capability
            || body["args"] != args
            || body["grant_epoch"] != pending.source.pin.epoch
            || body["correlation_id"] != request.correlation_id
        {
            return Err("guest read attempt binding mismatch".into());
        }
        Ok(())
    }
}

pub(crate) type Attempts = BTreeMap<String, Attempt>;

pub(crate) fn validate_attempts(attempts: &Attempts, ledger: &Ledger) -> Result<()> {
    for (id, attempt) in attempts {
        attempt.validate(
            ledger
                .pending
                .get(id)
                .ok_or("guest read attempt without pending request")?,
        )?;
    }
    Ok(())
}

/// Exposed requests are never retried. A terminal can remove their pending
/// entry, but a still-pending request must retain its exact original binding.
pub(crate) fn validate_attempt_transfer(
    initial: &Attempts,
    final_attempts: &Attempts,
    final_reads: &Ledger,
) -> Result<()> {
    validate_attempts(final_attempts, final_reads)?;
    for (id, attempt) in initial {
        if final_reads.pending.contains_key(id) && final_attempts.get(id) != Some(attempt) {
            return Err("guest read exposure lost or replaced across archive cutoff".into());
        }
    }
    Ok(())
}

pub(crate) fn request_args(request: &Request) -> Result<Value> {
    coglet_types::Value::serialized(&request.args)
        .map_err(|_| "invalid retained read arguments")?
        .deserialized()
        .map_err(|_| "invalid retained read arguments".into())
}

/// Reuse the frozen header shape, validating each private record under its
/// own version and keeping the private ledger out of the ordinary trace codec.
#[cfg(feature = "native-engine")]
pub(crate) fn validate_trace(profile: ContractProfile, value: &Value) -> Result<()> {
    let mut base = value.clone();
    base["version"] = json!("1.0");
    let map = base.as_object_mut().ok_or("invalid private trace")?;
    if map.remove("contract_profile") != Some(json!(profile)) {
        return Err("private archive contract profile mismatch".into());
    }
    let initial = parse_trace_ledger(map.remove("initial_reads"), &value["coglet"])?;
    let final_reads = parse_trace_ledger(map.remove("final_reads"), &value["coglet"])?;
    let initial_attempts = parse_trace_attempts(map.remove("initial_read_attempts"))?;
    let final_attempts = parse_trace_attempts(map.remove("final_read_attempts"))?;
    validate_attempts(&initial_attempts, &initial)?;
    validate_attempt_transfer(&initial_attempts, &final_attempts, &final_reads)?;
    for step in value["records"]
        .as_array()
        .ok_or("invalid private trace records")?
    {
        if step["version"] != VERSION {
            return Err("non-ABI-1.2 record in private trace".into());
        }
        record(profile, "step-record", step)?;
    }
    let trailing = &value["trailing_boundary"];
    if !trailing.is_null() {
        if trailing["version"] != VERSION {
            return Err("non-ABI-1.2 boundary in private trace".into());
        }
        record(profile, "boundary-record", trailing)?;
    }
    base["records"] = json!([]);
    base["trailing_boundary"] = Value::Null;
    profile.validate("trace", &base)
}

#[cfg(feature = "native-engine")]
fn parse_trace_ledger(value: Option<Value>, owner: &Value) -> Result<Ledger> {
    let value = value.ok_or("missing private trace read ledger")?;
    let ledger: Ledger =
        serde_json::from_value(value.clone()).map_err(|_| "invalid private trace read ledger")?;
    ledger.validate(owner)?;
    if value != json!(ledger) {
        return Err("noncanonical private trace read ledger".into());
    }
    Ok(ledger)
}

#[cfg(feature = "native-engine")]
fn parse_trace_attempts(value: Option<Value>) -> Result<Attempts> {
    let value = value.ok_or("missing private trace attempt bindings")?;
    let attempts: Attempts = serde_json::from_value(value.clone())
        .map_err(|_| "invalid private trace attempt bindings")?;
    if value != json!(attempts) {
        return Err("noncanonical private trace attempt bindings".into());
    }
    Ok(attempts)
}
