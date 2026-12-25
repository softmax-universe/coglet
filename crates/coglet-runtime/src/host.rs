use crate::ContractProfileExt;
use crate::{ContractProfile, Result, Snapshot, cbor};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub type EffectLedger = BTreeMap<String, BTreeSet<String>>;

/// Per-attempt transactional host. No I/O or dispatch. This entire value is
/// discarded on abort; only diagnostics survive in the immutable step record.
pub struct StepHost {
    pub files: Snapshot,
    pub calls: Vec<Value>,
    pub actions: Vec<Value>,
    pub timers: Vec<Value>,
    pub llm_requests: Vec<Value>,
    pub logs: Vec<Value>,
    /// Committed-on-success `/logs` appends in true invocation order across
    /// stdout/stderr/guest log files and host structured output.
    pub(crate) log_stream: Vec<crate::LogAppend>,
    pub ledger: EffectLedger,
    pub(crate) read_context: Option<crate::guest_read::Context>,
    pub(crate) reads: crate::guest_read::Ledger,
    time: u64,
    identity: Value,
    grants: Value,
    host_limit: u64,
    host_used: u64,
    pub(crate) diagnostic_bytes: u64,
    pub(crate) contract_profile: ContractProfile,
}
/// Retained call diagnostics are bounded independently of the (much larger)
/// host-boundary transfer budget so aborted records stay WAL-admissible.
pub(crate) const MAX_CALL_DIAGNOSTIC_BYTES: u64 = 4 * 1024 * 1024;

impl StepHost {
    pub(crate) fn new(
        files: Snapshot,
        ledger: EffectLedger,
        inputs: &Value,
        contract_profile: ContractProfile,
    ) -> Self {
        Self {
            files,
            ledger,
            calls: vec![],
            actions: vec![],
            timers: vec![],
            llm_requests: vec![],
            logs: vec![],
            log_stream: vec![],
            read_context: None,
            reads: Default::default(),
            time: inputs["logical_time"].as_u64().unwrap_or_default(),
            identity: inputs["coglet"].clone(),
            grants: inputs["grants"].clone(),
            host_limit: inputs["budgets"]["host_bytes"].as_u64().unwrap(),
            host_used: 0,
            diagnostic_bytes: 0,
            contract_profile,
        }
    }

    /// Copy and validate an import's raw bytes; return codes never come from a
    /// test script. The Wasm engine owns pointer bounds checks before this seam.
    pub fn import(&mut self, op: &str, raw: &[u8]) -> Result<i32> {
        if op == "read" {
            return self.stage_read(raw);
        }
        let (schema, kind) = match op {
            "emit" => ("action", "actions"),
            "timer" => ("timer-request", "timers"),
            "llm" => ("llm-request", "llm_requests"),
            "log" => ("log-entry", "logs"),
            _ => return Err(format!("unimplemented host operation: {op}")),
        };
        let argument: Option<Value> =
            crate::profile_codec::decode(self.contract_profile.rule(schema), raw)
                .ok()
                .and_then(|v| v.deserialized().ok());
        let mut result = 0;
        if let Some(argument) = &argument {
            if (op == "emit" && argument["coglet"] != self.identity)
                || (op == "llm"
                    && !matches!(
                        argument["capability"].as_str(),
                        Some("llm.complete" | "llm.chat")
                    ))
                || (op == "timer"
                    && self
                        .read_context
                        .as_ref()
                        .is_some_and(|context| context.sources.is_empty()))
                || (matches!(op, "emit" | "llm")
                    && !self
                        .grants
                        .as_array()
                        .ok_or("invalid grants")?
                        .contains(&argument["capability"]))
            {
                result = 2;
            } else if op != "log"
                && self
                    .ledger
                    .get(kind)
                    .is_some_and(|ids| ids.contains(argument["id"].as_str().unwrap()))
            {
                result = 4;
            } else if self
                .host_used
                .checked_add(raw.len() as u64)
                .is_none_or(|used| used > self.host_limit)
            {
                result = 3;
            }
        } else {
            result = 1;
        }
        let call = if let Some(argument) = argument {
            if result == 0 {
                self.host_used += raw.len() as u64;
                if op != "log" {
                    self.ledger
                        .entry(kind.into())
                        .or_default()
                        .insert(argument["id"].as_str().unwrap().into());
                }
                if op == "emit" {
                    self.actions.push(argument.clone());
                } else if op == "timer" {
                    self.timers.push(argument.clone());
                } else if op == "llm" {
                    self.llm_requests.push(argument.clone());
                } else {
                    let mut line = serde_json::to_vec(&argument).map_err(|e| e.to_string())?;
                    line.push(b'\n');
                    let file_offset = self.files.file_len("/logs/events.jsonl");
                    self.files.append_host_log(&line);
                    self.log_stream.push(crate::LogAppend {
                        path: "/logs/events.jsonl".into(),
                        file_offset,
                        bytes: line,
                    });
                    self.logs.push(argument.clone());
                }
            }
            json!({"op":op,"argument":argument,"result":result})
        } else {
            json!({"op":op,"argument_hex":hex::encode(raw),"result":1})
        };
        self.contract_profile.validate("call", &call)?;
        self.record_call(call)?;
        Ok(result)
    }

    // Diagnostics survive abort, including rejected and zero-byte calls. Bound
    // their actual materialized CBOR, not just copied argument bytes. Exceeding
    // the limit aborts the attempt so no effects from this call can commit.
    fn record_call(&mut self, call: Value) -> Result<()> {
        let next = self
            .diagnostic_bytes
            .saturating_add(crate::cbor_size(&call)? as u64);
        // The retained calls array adds a CBOR header (<= 9 bytes) to the row
        // bytes, so a capped guest reserves it. Guests with host_bytes <= 1 MiB
        // keep the historical 4 * host_bytes cap unchanged.
        let cap = self.host_limit.saturating_mul(4);
        let cap = if cap > MAX_CALL_DIAGNOSTIC_BYTES {
            MAX_CALL_DIAGNOSTIC_BYTES - 9
        } else {
            cap
        };
        if next > cap {
            return Err("resource_exhausted: host call diagnostics".into());
        }
        self.diagnostic_bytes = next;
        self.calls.push(call);
        Ok(())
    }

    fn stage_read(&mut self, raw: &[u8]) -> Result<i32> {
        use coglet_types::staged_read::Request;
        let Some(context) = &self.read_context else {
            return Err("read import outside guest-read-1.2".into());
        };
        let Ok(request) = Request::decode(raw) else {
            self.record_call(json!({"op":"read","result":1}))?;
            return Ok(1);
        };
        let source = context.sources.get(&request.surface).filter(|source| {
            source.reads.contains(&request.capability)
                && self
                    .grants
                    .as_array()
                    .is_some_and(|grants| grants.contains(&json!(request.capability)))
        });
        let result = if request.deadline <= self.time
            || request.deadline.saturating_sub(self.time) > 60_000_000
        {
            1
        } else if source.is_none() {
            2
        } else if request
            .deadline
            .checked_sub(self.time)
            .is_none_or(|d| d == 0 || d > 60_000_000)
        {
            1
        } else if self.reads.ids.contains(&request.id) {
            4
        } else if self.reads.pending.len() >= crate::guest_read::MAX_PENDING
            || self
                .host_used
                .checked_add(raw.len() as u64)
                .is_none_or(|used| used > self.host_limit)
        {
            3
        } else {
            0
        };
        if result == 1 {
            self.record_call(json!({"op":"read","result":1}))?;
            return Ok(1);
        }
        let raw = hex::encode(raw);
        if result == 0 {
            self.host_used += (raw.len() / 2) as u64;
            self.reads.ids.insert(request.id.clone());
            self.reads.pending.insert(
                request.id,
                crate::guest_read::Pending {
                    raw: raw.clone(),
                    source: source.unwrap().clone(),
                    code_hash: context.code_hash.clone(),
                    installed_revision: context.installed_revision.clone(),
                    manifest_hash: context.manifest_hash.clone(),
                },
            );
        }
        self.record_call(json!({"op":"read","argument_hex":raw,"result":result}))?;
        Ok(result)
    }

    pub fn guest_write(&mut self, path: &str, bytes: &[u8]) -> Result<()> {
        let before = self.files.file_len(path);
        self.files.guest_write(path, bytes)?;
        // Append-only mount: success implies the old bytes are an exact prefix.
        if path.starts_with("/logs/") && bytes.len() as u64 > before {
            self.log_stream.push(crate::LogAppend {
                path: path.into(),
                file_offset: before,
                bytes: bytes[before as usize..].to_vec(),
            });
        }
        Ok(())
    }

    pub fn import_value(&mut self, op: &str, argument: &Value) -> Result<i32> {
        self.import(op, &cbor(argument)?)
    }
}
