//! Read-only AI-call metadata from one explicitly selected, authorized archive.
//!
//! Discover archive IDs with [`Store::query`], then authorize the selected archive
//! exactly as for [`Store::fetch`]. This is not an authorization API or a live
//! control endpoint. Hashes/references do not anonymize private archives.
use crate::{Result, Store};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const MAX_ROWS: usize = 100;
pub const MAX_PATTERN_BYTES: usize = 256;

/// Filters are ANDed. `after` is an exclusive, one-based AI-call sequence in
/// this exact archive, not a step, timestamp, or cross-run cursor. Keep the same
/// archive ID and filters when paging; limit may change. None starts at zero.
#[derive(Debug, Clone)]
pub struct AiLogQuery<'a> {
    pub coglet: Option<&'a str>,
    pub after: Option<u64>,
    pub limit: usize,
    /// Case-sensitive literal substring of the returned metadata JSON only.
    /// Private prompts, replies, snapshots and arbitrary input fields are never
    /// searched (including when the pattern happens to be regex syntax).
    pub pattern: Option<&'a str>,
}
impl Default for AiLogQuery<'_> {
    fn default() -> Self {
        Self {
            coglet: None,
            after: None,
            limit: 50,
            pattern: None,
        }
    }
}

impl Store {
    /// Project retained `llm` host-call attempts in invocation order, including
    /// rejected/aborted attempts. No generic "decision" call exists in the frozen
    /// ABI, so logs, actions and arbitrary guest fields are not guessed as calls.
    ///
    /// Rows contain JSON-pointer request references, not request bytes. Reply
    /// references name a line in the final retained `/data/inbox.jsonl`, and are
    /// attached only to successful, committed requests. `reason`, `why`, plan,
    /// repairs, tools, latency and spend are null: the ABI has no typed per-call
    /// fields for them. Step wall usage is NOT model latency; arbitrary provider
    /// output/input is NOT trusted telemetry or a parsed plan.
    ///
    /// The existing Store byte policy bounds fetch/validation work; result count
    /// is additionally capped at 100 and the Store query-row policy. Full archive
    /// validation precedes filtering. Diagnostics intentionally hide parser data.
    /// This call does not change storage, grants, runtime state or export policy.
    pub fn read_ai_log(&self, archive: &str, q: AiLogQuery<'_>) -> Result<Value> {
        if q.limit == 0 || q.limit > MAX_ROWS || q.limit > self.limits.query_rows {
            return Err("invalid AI log limit".into());
        }
        if q.coglet.is_some_and(|s| s.is_empty() || s.len() > 128)
            || q.pattern
                .is_some_and(|s| s.is_empty() || s.len() > MAX_PATTERN_BYTES)
        {
            return Err("invalid AI log filter".into());
        }
        let bytes = self
            .fetch(archive)
            .map_err(|_| "invalid or unavailable AI log archive")?;
        let trace: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid AI log archive")?;
        let mut rows = Vec::new();
        let mut next_after = None;
        if q.coglet.is_some_and(|s| trace["coglet"] != s) {
            return Ok(json!({"rows":rows,"next_after":next_after}));
        }
        // Only decode the final inbox once. Earlier snapshots are immutable
        // prefixes; no future/live inbox is consulted to fill missing replies.
        let files = if !trace["trailing_boundary"].is_null() {
            &trace["trailing_boundary"]["output_files"]
        } else if let Some(last) = trace["records"].as_array().and_then(|r| r.last()) {
            &last["output_files"]
        } else {
            &trace["initial_files"]
        };
        let mut replies = BTreeMap::new();
        if let Some(encoded) = files["/data/inbox.jsonl"].as_str() {
            let raw = hex::decode(encoded).map_err(|_| "invalid AI log inbox")?;
            for line in raw.split(|b| *b == b'\n').filter(|s| !s.is_empty()) {
                let message: Value =
                    serde_json::from_slice(line).map_err(|_| "invalid AI log inbox")?;
                if message["event"]["kind"] == "llm.reply" {
                    if let Some(id) = message["event"]["payload"]["request_id"].as_str() {
                        replies.insert(id.to_owned(), message["index"].clone());
                    }
                }
            }
        }
        let mut sequence = 0u64;
        for (step_index, record) in trace["records"]
            .as_array()
            .ok_or("invalid AI log records")?
            .iter()
            .enumerate()
        {
            for (call_index, call) in record["calls"]
                .as_array()
                .ok_or("invalid AI log calls")?
                .iter()
                .enumerate()
            {
                if call["op"] != "llm" {
                    continue;
                }
                sequence += 1;
                if sequence <= q.after.unwrap_or(0) {
                    continue;
                }
                let reply = if call["result"] == 0 && record["status"] == "committed" {
                    call["argument"]["id"]
                        .as_str()
                        .and_then(|id| replies.get(id))
                        .map(|index| json!({"path":"/data/inbox.jsonl","index":index}))
                } else {
                    None
                };
                let row = json!({"sequence":sequence,"coglet":trace["coglet"],
                    "step":record["step"],"call":call_index,"kind":"llm",
                    "result":call["result"],"step_status":record["status"],
                    "request_ref":format!("/records/{step_index}/calls/{call_index}"),
                    "reply_ref":reply,"reason":null,"why":null,"plan_ref":null,
                    "repair_refs":null,"tool_refs":null,"latency_ms":null,"spend":null});
                if q.pattern.is_some_and(|p| !row.to_string().contains(p)) {
                    continue;
                }
                if rows.len() == q.limit {
                    next_after = rows.last().and_then(|r: &Value| r["sequence"].as_u64());
                    return Ok(json!({"rows":rows,"next_after":next_after}));
                }
                rows.push(row);
            }
        }
        Ok(json!({"rows":rows,"next_after":next_after}))
    }
}
