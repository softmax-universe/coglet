//! Private ABI 1.2 custody shared by execution and journal reconstruction.
use crate::ContractProfileExt;
use crate::{ContractProfile, Result, cbor, digest, validate};
use coglet_types::staged_read::{MAX_REQUEST_BYTES, Request};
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
        // The enclosing record selects the name grammar for the local profile.
        validate("guest_read12::s02-read12-context", value)?;
        let context: Self =
            serde_json::from_value(value.clone()).map_err(|_| "invalid guest read context")?;
        for (surface, source) in &context.sources {
            if surface != &source.pin.surface
                || owner != &source.pin.coglet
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
        decode_request(&self.raw)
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
        validate("guest_read12::s02-read12-ledger", &json!(self))?;
        for (id, pending) in &self.pending {
            let request = pending.request()?;
            if &request.id != id
                || !self.ids.contains(id)
                || pending.source.pin.surface != request.surface
                || owner != &pending.source.pin.coglet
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

fn rule(profile: ContractProfile, name: &str) -> String {
    let prefix = match profile {
        ContractProfile::Surface01 => "read12",
        ContractProfile::Surface02 => "s02-read12",
    };
    format!("guest_read12::{prefix}-{name}")
}

pub(crate) fn manifest(profile: ContractProfile, value: &Value) -> Result<()> {
    validate(&rule(profile, "manifest"), value)
        .map_err(|error| format!("invalid ABI 1.2 manifest: {error}"))
}

pub(crate) fn record(profile: ContractProfile, name: &str, value: &Value) -> Result<()> {
    if value["version"] != VERSION {
        return profile.validate(name, value);
    }
    match name {
        "step-record" => {
            validate(&rule(profile, name), value)?;
            validate_step_semantics(profile, value)
        }
        "boundary-record" => validate("guest_read12::read12-boundary-record", value),
        _ => Err(format!("unsupported ABI 1.2 record rule: {name}")),
    }
}

fn validate_step_semantics(profile: ContractProfile, value: &Value) -> Result<()> {
    let context = Context::parse(
        &value["read_context"],
        &value["coglet"],
        value["logical_time"]
            .as_u64()
            .ok_or("missing logical time")?,
    )?;
    if context.sources.is_empty() {
        validate_negative_wake(profile, value)?;
    }
    for call in value["calls"].as_array().ok_or("missing calls")? {
        if call["op"] == "read" && call["result"] != 1 {
            let raw = call["argument_hex"]
                .as_str()
                .ok_or("missing read call argument")?;
            decode_request(raw)?;
        }
    }
    Ok(())
}

// The authority-free continuation can carry only a sanitized terminal wake.
// Recheck its committed input bytes during journal validation and private replay.
fn validate_negative_wake(profile: ContractProfile, record: &Value) -> Result<()> {
    let invalid = "empty guest read authority requires a sanitized terminal wake";
    let events = record["events"].as_array().ok_or(invalid)?;
    let [wake] = events.as_slice() else {
        return Err(invalid.into());
    };
    if record["grants"] != json!([]) || wake["kind"] != "runtime.inbox" {
        return Err(invalid.into());
    }
    let path = "/data/inbox.jsonl";
    let bytes = record["input_files"][path].as_str().ok_or(invalid)?;
    let snapshot = crate::Snapshot::new(BTreeMap::from([(path.into(), bytes.into())]))?;
    let inbox = crate::boundary::inbox_shared(&snapshot, profile)?;
    let index = wake["payload"]["index"]
        .as_u64()
        .and_then(|index| usize::try_from(index).ok())
        .ok_or(invalid)?;
    let message = inbox.get(index).ok_or(invalid)?;
    let is_negative = |message: &Value| {
        message["event"]["kind"] == REPLY && message["event"]["payload"]["ok"] == false
    };
    if !is_negative(message)
        || wake["source"] != record["coglet"]
        || wake["payload"] != json!({"index":index,"id":message["id"]})
        || wake["correlation_id"] != message["event"]["correlation_id"]
        || record["boundary"]
            .as_array()
            .ok_or(invalid)?
            .iter()
            .any(|change| {
                change["method"] != REPLY
                    || !inbox
                        .iter()
                        .any(|message| message["id"] == change["audit_id"] && is_negative(message))
            })
    {
        return Err(invalid.into());
    }
    Ok(())
}

fn decode_request(raw: &str) -> Result<Request> {
    if raw.len() > MAX_REQUEST_BYTES * 2 {
        return Err("read request too large".into());
    }
    let bytes = hex::decode(raw).map_err(|_| "invalid retained guest read request")?;
    if hex::encode(&bytes) != raw {
        return Err("noncanonical retained read request".into());
    }
    coglet_types::decode_typed("guest_read12::read12-request", &bytes)
}

pub(crate) fn inbox_identity(owner: &Value, id: &str) -> Result<String> {
    Ok(digest(&cbor(&json!([REPLY, owner, id]))?)[..32].to_owned())
}

pub(crate) fn validate_reply(payload: &Value) -> Result<()> {
    validate("guest_read12::read12-reply", payload)
}

#[cfg(any(feature = "native-engine", test))]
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
        validate("guest_read12::read12-attempt", &json!(self))?;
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
    validate("guest_read12::read12-attempts", &json!(attempts))?;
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

/// Validate the authenticated private header and its versioned records before
/// checking the retained request and attempt bindings.
#[cfg(feature = "native-engine")]
pub(crate) fn validate_trace(profile: ContractProfile, value: &Value) -> Result<()> {
    validate(&rule(profile, "trace"), value)?;
    let owner = &value["coglet"];
    let initial = parse_trace_ledger(&value["initial_reads"], owner)?;
    let final_reads = parse_trace_ledger(&value["final_reads"], owner)?;
    let initial_attempts = parse_trace_attempts(&value["initial_read_attempts"])?;
    let final_attempts = parse_trace_attempts(&value["final_read_attempts"])?;
    validate_attempts(&initial_attempts, &initial)?;
    validate_attempt_transfer(&initial_attempts, &final_attempts, &final_reads)?;
    for step in value["records"]
        .as_array()
        .ok_or("missing private trace records")?
    {
        validate_step_semantics(profile, step)?;
    }
    Ok(())
}

#[cfg(feature = "native-engine")]
fn parse_trace_ledger(value: &Value, owner: &Value) -> Result<Ledger> {
    let ledger: Ledger =
        serde_json::from_value(value.clone()).map_err(|_| "invalid private trace read ledger")?;
    ledger.validate(owner)?;
    if *value != json!(ledger) {
        return Err("noncanonical private trace read ledger".into());
    }
    Ok(ledger)
}

#[cfg(feature = "native-engine")]
fn parse_trace_attempts(value: &Value) -> Result<Attempts> {
    let attempts: Attempts = serde_json::from_value(value.clone())
        .map_err(|_| "invalid private trace attempt bindings")?;
    if *value != json!(attempts) {
        return Err("noncanonical private trace attempt bindings".into());
    }
    Ok(attempts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Value {
        let cases: Vec<Value> = serde_json::from_str(include_str!(
            "../../../spec/fixtures/guest_read12/cases.json"
        ))
        .unwrap();
        cases.into_iter().find(|case| case["name"] == name).unwrap()["value"].clone()
    }

    #[test]
    fn guest_read_generated_routing_preserves_pinned_semantics() {
        let step = fixture("surface02-step-record");
        record(ContractProfile::Surface02, "step-record", &step).unwrap();
        assert!(record(ContractProfile::Surface01, "step-record", &step).is_err());
        let surface = fixture("request")["surface"].as_str().unwrap().to_owned();

        let mut expired = step.clone();
        expired["read_context"]["sources"][&surface]["expires"] = step["logical_time"].clone();
        assert!(record(ContractProfile::Surface02, "step-record", &expired).is_err());

        let mut malformed = step;
        malformed["calls"] = json!([{"op":"read","argument_hex":"a0","result":0}]);
        assert!(record(ContractProfile::Surface02, "step-record", &malformed).is_err());
    }

    #[test]
    fn guest_read_authority_free_step_requires_sanitized_inbox_wake() {
        let profile = ContractProfile::Surface02;
        let mut step = fixture("surface02-step-record");
        step["read_context"]["sources"] = json!({});
        step["grants"] = json!([]);
        step["boundary"] = json!([]);
        step["calls"] = json!([]);
        assert!(record(profile, "step-record", &step).is_err());

        let request = fixture("request");
        let id = inbox_identity(&step["coglet"], request["id"].as_str().unwrap()).unwrap();
        let mut inbox = json!({
            "index":0, "id":id, "sender":step["coglet"],
            "event":{
                "source":step["coglet"], "kind":REPLY, "seq":0,
                "logical_time":step["logical_time"], "correlation_id":request["correlation_id"],
                "payload":failure(&request["id"], "permission_denied")
            }
        });
        let inbox_file = |message: &Value| hex::encode(format!("{message}\n"));
        step["input_files"]["/data/inbox.jsonl"] = json!(inbox_file(&inbox));
        step["events"] = json!([{
            "source":step["coglet"], "kind":"runtime.inbox", "seq":1,
            "logical_time":step["logical_time"], "correlation_id":request["correlation_id"],
            "payload":{"index":0,"id":id}
        }]);
        record(profile, "step-record", &step).unwrap();

        inbox["event"]["payload"] = fixture("successful-reply");
        step["input_files"]["/data/inbox.jsonl"] = json!(inbox_file(&inbox));
        assert!(record(profile, "step-record", &step).is_err());
    }
}
