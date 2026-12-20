//! Opt-in asynchronous compaction summary over the ordinary `llm.complete` / `llm.reply`
//! ABI. Planning and the prompt are the SDK's (`plan_compaction`); this module only keeps
//! the custody ledger. A request is staged at most once, in the same transaction that
//! persists its pending identity. Any terminal outcome (reply, failure, rejection or host
//! refusal) is final: nothing here resends, and the host keeps keys, attribution, budget
//! and authority. The component never replaces a transcript; it writes one immutable,
//! bounded result file the host runner may read. Not a disclosure grant for other coglets.
use crate::commands::{SummarizeSpec, plan};
use coglet_guest_rust::{Context, Host, HostError, LlmRequest};
use coglet_memory::diary::{Diary, DiaryInjection, Trace};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub const LEDGER: &str = "/data/narrator-summaries.json";
pub const REPLY_KIND: &str = "llm.reply";
pub const MAX_SUMMARY_BYTES: usize = 16 * 1024;
pub const MAX_REQUESTS: usize = 256;
const MAX_ROUTE_BYTES: usize = 128;

/// Immutable result destination, fixed when the request is staged.
pub fn summary_path(step: u64) -> String {
    format!("/data/narrator-summary-{step:016}.json")
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Pending,
    Succeeded,
    /// The gateway recorded a failure reply.
    Failed,
    /// A succeeded reply whose output was unusable.
    Rejected,
    /// The host refused to stage the request; nothing was sent.
    Refused,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    step: u64,
    request_id: String,
    correlation_id: String,
    llm_sender: String,
    cut: u64,
    summarized_runs: Vec<String>,
    diary: DiaryInjection,
    destination: String,
    state: State,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ledger {
    version: u32,
    entries: Vec<Entry>,
}

impl Default for Ledger {
    fn default() -> Self {
        Self {
            version: crate::commands::CONTRACT_VERSION,
            entries: Vec::new(),
        }
    }
}

impl Ledger {
    pub fn parse(bytes: &[u8]) -> Result<Self, HostError> {
        let ledger: Self = serde_json::from_slice(bytes).map_err(crate::invalid)?;
        let ordered = ledger.entries.windows(2).all(|w| w[0].step < w[1].step);
        let sound = ledger.entries.iter().all(|e| {
            e.destination == summary_path(e.step)
                && ledger
                    .entries
                    .iter()
                    .filter(|o| o.request_id == e.request_id)
                    .count()
                    == 1
        });
        if ledger.version != crate::commands::CONTRACT_VERSION
            || !ordered
            || !sound
            || ledger.entries.len() > MAX_REQUESTS
            || ledger.encode()? != bytes
        {
            return Err(HostError::InvalidArgument);
        }
        Ok(ledger)
    }
    pub fn encode(&self) -> Result<Vec<u8>, HostError> {
        serde_json::to_vec(self).map_err(crate::invalid)
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    /// Every recorded request was staged at an already-consumed inbox position.
    pub fn newest_step(&self) -> Option<u64> {
        self.entries.last().map(|e| e.step)
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Output<'a> {
    SummarizationRequest {
        step: u64,
        request_id: &'a str,
        correlation_id: &'a str,
        llm_sender: &'a str,
        route: &'a str,
        cut: u64,
        summarized_runs: &'a [String],
        diary: &'a DiaryInjection,
        destination: &'a str,
    },
    Summary {
        step: u64,
        request_id: &'a str,
        cut: u64,
        summarized_runs: &'a [String],
        diary: &'a DiaryInjection,
        text: &'a str,
    },
    SummaryFailed {
        step: u64,
        request_id: &'a str,
        cut: u64,
        reason: State,
    },
}

fn bytes(output: &Output<'_>) -> Result<Vec<u8>, HostError> {
    serde_json::to_vec(output).map_err(crate::invalid)
}

fn source_id(id: &str) -> bool {
    ["coglet:", "surface:", "hub:"].iter().any(|prefix| {
        id.strip_prefix(prefix).is_some_and(|hex| {
            hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
    })
}

/// Plan like `compact`; on an eligible cut freeze the trace boundary, record the pending
/// entry and queue the one request. No eligible cut returns `None`: no entry, no request.
pub fn stage(
    step: u64,
    row: &Value,
    spec: SummarizeSpec,
    diary: &Diary,
    trace: &mut Trace,
    ledger: &mut Ledger,
    requests: &mut Vec<LlmRequest>,
) -> Result<Option<Vec<u8>>, HostError> {
    if !source_id(&spec.llm_sender) || spec.route.is_empty() || spec.route.len() > MAX_ROUTE_BYTES {
        return Err(HostError::InvalidArgument);
    }
    let (Some(request_id), Some(correlation_id)) =
        (row["id"].as_str(), row["event"]["correlation_id"].as_str())
    else {
        return Err(HostError::InvalidArgument);
    };
    let hex32 =
        |id: &str| id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if !hex32(request_id) || !hex32(correlation_id) {
        return Err(HostError::InvalidArgument);
    }
    if ledger.entries.iter().any(|e| e.request_id == request_id) {
        return Err(HostError::Conflict);
    }
    if ledger.entries.len() >= MAX_REQUESTS {
        return Err(HostError::ResourceExhausted);
    }
    let Some(plan) = plan(
        &spec.own,
        spec.runs_kept,
        spec.budget,
        spec.diary_lines,
        spec.batches,
        diary,
    )?
    else {
        return Ok(None);
    };
    trace
        .record_compaction(step, &plan)
        .map_err(|_| HostError::InvalidArgument)?;
    let entry = Entry {
        step,
        request_id: request_id.to_owned(),
        correlation_id: correlation_id.to_owned(),
        llm_sender: spec.llm_sender,
        cut: plan.cut as u64,
        summarized_runs: plan.summarized_runs,
        diary: plan.diary,
        destination: summary_path(step),
        state: State::Pending,
    };
    requests.push(LlmRequest {
        id: entry.request_id.clone(),
        correlation_id: entry.correlation_id.clone(),
        capability: "llm.complete".into(),
        model: spec.route.clone(),
        input: BTreeMap::from([("prompt".to_owned(), coglet_types::Value::Text(plan.prompt))]),
    });
    let body = bytes(&Output::SummarizationRequest {
        step,
        request_id: &entry.request_id,
        correlation_id: &entry.correlation_id,
        llm_sender: &entry.llm_sender,
        route: &spec.route,
        cut: entry.cut,
        summarized_runs: &entry.summarized_runs,
        diary: &entry.diary,
        destination: &entry.destination,
    })?;
    ledger.entries.push(entry);
    Ok(Some(body))
}

/// Hand each queued request to the host once, after the whole batch validated. A refusal
/// stages nothing and is recorded as terminal, never retried.
pub fn issue<H: Host>(
    ctx: &mut Context<'_, H>,
    ledger: &mut Ledger,
    requests: Vec<LlmRequest>,
    outputs: &mut Vec<(String, Vec<u8>)>,
) -> Result<(), HostError> {
    for request in requests {
        if ctx.llm(&request).is_ok() {
            continue;
        }
        let entry = ledger
            .entries
            .iter_mut()
            .find(|e| e.request_id == request.id)
            .ok_or(HostError::InvalidArgument)?;
        entry.state = State::Refused;
        outputs.push(terminal(entry, None)?);
    }
    Ok(())
}

fn terminal(entry: &Entry, text: Option<&str>) -> Result<(String, Vec<u8>), HostError> {
    let body = match text {
        Some(text) => bytes(&Output::Summary {
            step: entry.step,
            request_id: &entry.request_id,
            cut: entry.cut,
            summarized_runs: &entry.summarized_runs,
            diary: &entry.diary,
            text,
        })?,
        None => bytes(&Output::SummaryFailed {
            step: entry.step,
            request_id: &entry.request_id,
            cut: entry.cut,
            reason: entry.state,
        })?,
    };
    Ok((entry.destination.clone(), body))
}

/// Consume one `llm.reply` inbox row. Only the configured sender's reply bearing the
/// pending request ID and its retained correlation ID counts; anything else, including a
/// duplicate or late reply, is ignored and cannot change custody.
pub fn reply(row: &Value, ledger: &mut Ledger) -> Result<Option<(String, Vec<u8>)>, HostError> {
    let event = &row["event"];
    let payload = &event["payload"];
    let Some(entry) = ledger.entries.iter_mut().find(|e| {
        e.state == State::Pending
            && Some(e.step) < row["index"].as_u64()
            && row["sender"].as_str() == Some(e.llm_sender.as_str())
            && event["source"] == row["sender"]
            && payload["request_id"].as_str() == Some(e.request_id.as_str())
            && event["correlation_id"].as_str() == Some(e.correlation_id.as_str())
    }) else {
        return Ok(None);
    };
    let text = (payload["status"] == "succeeded")
        .then(|| payload["output"]["text"].as_str())
        .flatten()
        .filter(|t| !t.is_empty() && t.len() <= MAX_SUMMARY_BYTES);
    entry.state = match (payload["status"] == "succeeded", text) {
        (_, Some(_)) => State::Succeeded,
        (true, None) => State::Rejected,
        (false, _) => State::Failed,
    };
    terminal(entry, text).map(Some)
}
