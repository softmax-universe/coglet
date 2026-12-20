//! The per-think work budget and call history.

use std::collections::HashSet;

use serde_json::Value;

use super::args::parse_args;
use super::canonical::canonical_key;
use super::limits::{
    MAX_CALLS, MAX_HISTORY_BYTES, MAX_NODES, MAX_REPEAT_BYTES, MAX_REPLY_BYTES, REPEAT_COUNT,
};
use super::outcome::{Recall, Refusal, ReplyDecision};
use super::reply::has_repeated_run;

/// One finite work budget and a non-evicting call history for an entire think.
///
/// Tool charge = canonical `[tool,args]` UTF-8 bytes + 1. Recall charge = item
/// count + 1. Reply charge = UTF-8 bytes * 32 * 3 + 1 (scan bound), charged
/// before scanning. [`Think::charge_thinking`] accounts caller-supplied work,
/// including repair turns. There is no refund, reset, restore or mutable
/// budget/history API.
#[derive(Debug)]
pub struct Think {
    budget: u64,
    used: u64,
    calls: HashSet<Vec<u8>>,
    history_bytes: usize,
    stopped: bool,
}

impl Think {
    /// Start a genuinely new think with a deterministic work budget (local work
    /// units, not tokens, time or spend).
    pub fn new(work_budget: u64) -> Self {
        Self {
            budget: work_budget,
            used: 0,
            calls: HashSet::new(),
            history_bytes: 0,
            stopped: false,
        }
    }

    pub fn used(&self) -> u64 {
        self.used
    }

    pub fn remaining(&self) -> u64 {
        self.budget - self.used
    }

    pub fn call_count(&self) -> usize {
        self.calls.len()
    }

    pub fn history_bytes(&self) -> usize {
        self.history_bytes
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    fn running(&self) -> Result<(), Refusal> {
        if self.stopped {
            Err(Refusal::Stopped)
        } else {
            Ok(())
        }
    }

    fn charge(&mut self, units: u64) -> Result<(), Refusal> {
        if units > self.remaining() {
            return Err(Refusal::Budget);
        }
        self.used += units;
        Ok(())
    }

    /// Charge caller-defined work against the SAME budget as tool, recall and
    /// reply work, including repair turns.
    pub fn charge_thinking(&mut self, units: u64) -> Result<(), Refusal> {
        self.running()?;
        self.charge(units)
    }

    /// Reserve an exact tool-name/canonical-arguments pair once per think.
    /// Validation, duplicate and capacity checks all precede any state change.
    pub fn admit_tool(&mut self, tool: &str, args: &Value) -> Result<(), Refusal> {
        self.running()?;
        let key = canonical_key(tool, args)?;
        if self.calls.contains(&key) {
            return Err(Refusal::DuplicateTool);
        }
        if self.calls.len() >= MAX_CALLS || key.len() > MAX_HISTORY_BYTES - self.history_bytes {
            return Err(Refusal::Limit);
        }
        self.charge(key.len() as u64 + 1)?;
        self.history_bytes += key.len();
        self.calls.insert(key);
        Ok(())
    }

    /// Strict bounded raw-JSON entry point; the tool name is an ordinary string.
    pub fn admit_tool_json(&mut self, tool: &str, arguments_json: &str) -> Result<(), Refusal> {
        self.running()?;
        let args = parse_args(arguments_json)?;
        self.admit_tool(tool, &args)
    }

    /// Charge `results.len() + 1` and return explicit feedback. Always forward
    /// [`Recall::message`], especially for empty results.
    pub fn recall<'a, T>(&mut self, results: &'a [T]) -> Result<Recall<'a, T>, Refusal> {
        self.running()?;
        if results.len() > MAX_NODES {
            return Err(Refusal::Limit);
        }
        self.charge(results.len() as u64 + 1)?;
        Ok(Recall { results })
    }

    /// Inspect the WHOLE accumulated reply, never just the latest chunk. Hold all
    /// chunks until the final check. Three contiguous identical runs of 1..=32
    /// UTF-8 bytes (whole scalars only) anywhere latch [`ReplyDecision::Stop`].
    /// Limits never truncate text; discard the reply on stop or refusal.
    pub fn check_reply(&mut self, accumulated_reply: &str) -> Result<ReplyDecision, Refusal> {
        self.running()?;
        let data = accumulated_reply.as_bytes();
        if data.len() > MAX_REPLY_BYTES {
            return Err(Refusal::Limit);
        }
        self.charge((data.len() * MAX_REPEAT_BYTES * REPEAT_COUNT) as u64 + 1)?;
        if has_repeated_run(accumulated_reply) {
            self.stopped = true;
            return Ok(ReplyDecision::Stop);
        }
        Ok(ReplyDecision::Continue)
    }
}
