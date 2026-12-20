//! Caller-owned, offline hygiene for one explicit think. No provider or action is invoked.
//!
//! Keep one [`Think`] across all tool/repair turns; only construct a new one for a
//! genuinely new think. Admission reserves the call even if downstream dispatch fails:
//! retries within this think must not accidentally repeat a possibly-entered effect.
//! The caller must check admission *before* dispatch and honor [`ReplyDecision::Stop`].
//! See `examples/hygiene.rs` for an executable caller loop.
use crate::{Budget, Exhausted};
use serde_json::Value;
use std::io::{self, Write};

pub const MAX_CALL_BYTES: usize = 4096;
pub const MAX_CALLS: usize = 64;
pub const MAX_HISTORY_BYTES: usize = 32 * 1024;
pub const MAX_REPLY_BYTES: usize = 4096;
pub const MAX_NODES: usize = 512;
pub const MAX_DEPTH: usize = 16;
/// Exact UTF-8 substrings of 1..=32 bytes repeated contiguously three times stop a reply.
pub const MAX_REPEAT_BYTES: usize = 32;
pub const REPEAT_COUNT: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    DuplicateTool,
    Limit,
    InvalidCall,
    Budget,
    Stopped,
}
impl From<Exhausted> for Refusal {
    fn from(_: Exhausted) -> Self {
        Self::Budget
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyDecision {
    Continue,
    Stop,
}

/// Explicit empty result, not an absent message that could be mistaken for success.
#[derive(Debug, PartialEq, Eq)]
pub enum Recall<'a, T> {
    Found(&'a [T]),
    FoundNothing,
}
impl<T> Recall<'_, T> {
    pub fn message(&self) -> Option<&'static str> {
        match self {
            Self::FoundNothing => Some("Recall found nothing."),
            Self::Found(_) => None,
        }
    }
}

/// A bounded history and the single supplied work budget for an entire think.
/// All `Err` results leave both history and budget unchanged. No evictions, implicit
/// resets, mutable budget access, or serialization restore can erase prior admission.
#[derive(Debug)]
pub struct Think {
    budget: Budget,
    calls: Vec<Vec<u8>>,
    history_bytes: usize,
    stopped: bool,
}
impl Think {
    /// Explicitly begin a new think, taking ownership of the supplied budget (including
    /// any work already charged to it). Never call this merely to retry a refused turn.
    pub fn new(budget: Budget) -> Self {
        Self {
            budget,
            calls: Vec::new(),
            history_bytes: 0,
            stopped: false,
        }
    }

    pub fn used(&self) -> u64 {
        self.budget.used()
    }
    pub fn call_count(&self) -> usize {
        self.calls.len()
    }
    pub fn history_bytes(&self) -> usize {
        self.history_bytes
    }
    pub fn stopped(&self) -> bool {
        self.stopped
    }

    fn running(&self) -> Result<(), Refusal> {
        if self.stopped {
            Err(Refusal::Stopped)
        } else {
            Ok(())
        }
    }

    /// Charge caller-supplied deterministic thinking work, shared with all other turns.
    pub fn charge_thinking(&mut self, units: u64) -> Result<(), Refusal> {
        self.running()?;
        self.budget.charge(units)?;
        Ok(())
    }

    /// Admit an exact tool-name + canonical JSON argument pair once. Objects are sorted
    /// recursively; arrays, string bytes, integer values, and JSON types remain distinct.
    /// This guest-side profile accepts only i64/u64 integers (not floats), and refuses
    /// empty tool names. Input must already be a decoded Value: parsing is caller-owned.
    /// Work charge is canonical byte length + 1; checks are bounded even on refusal.
    pub fn admit_tool(&mut self, tool: &str, args: &Value) -> Result<(), Refusal> {
        self.running()?;
        if tool.is_empty() {
            return Err(Refusal::InvalidCall);
        }
        if tool.len() > MAX_CALL_BYTES {
            return Err(Refusal::Limit);
        }
        let mut nodes = 0;
        let mut bytes = tool.len();
        preflight(args, 0, &mut nodes, &mut bytes)?;
        let mut key = Bounded(Vec::new());
        // JSON tuple framing prevents ambiguity between tool name and argument bytes.
        key.write_all(b"[").map_err(|_| Refusal::Limit)?;
        serde_json::to_writer(&mut key, tool).map_err(|_| Refusal::Limit)?;
        key.write_all(b",").map_err(|_| Refusal::Limit)?;
        canonical(args, &mut key).map_err(|_| Refusal::Limit)?;
        key.write_all(b"]").map_err(|_| Refusal::Limit)?;
        let key = key.0;
        if self.calls.contains(&key) {
            return Err(Refusal::DuplicateTool);
        }
        if self.calls.len() == MAX_CALLS || self.history_bytes + key.len() > MAX_HISTORY_BYTES {
            return Err(Refusal::Limit);
        }
        self.budget.charge(key.len() as u64 + 1)?;
        self.history_bytes += key.len();
        self.calls.push(key);
        Ok(())
    }

    /// Report recall explicitly; result bytes remain borrowed and caller-owned.
    /// One unit per result plus one for the operation; at most MAX_NODES results.
    pub fn recall<'a, T>(&mut self, results: &'a [T]) -> Result<Recall<'a, T>, Refusal> {
        self.running()?;
        if results.len() > MAX_NODES {
            return Err(Refusal::Limit);
        }
        self.budget.charge(results.len() as u64 + 1)?;
        Ok(if results.is_empty() {
            Recall::FoundNothing
        } else {
            Recall::Found(results)
        })
    }

    /// Inspect the entire accumulated reply, not just the latest streaming chunk.
    /// Never truncate or normalize. The caller must withhold the reply until checked.
    /// Detects any contiguous exact short run; a long repeated paragraph (>32 bytes)
    /// alone is not a short run. Charges the fixed worst-case scan bound before work.
    /// Stop is a successful terminal decision, not a refusal; it latches for this think.
    pub fn check_reply(&mut self, reply: &str) -> Result<ReplyDecision, Refusal> {
        self.running()?;
        if reply.len() > MAX_REPLY_BYTES {
            return Err(Refusal::Limit);
        }
        self.budget
            .charge((reply.len() * MAX_REPEAT_BYTES * REPEAT_COUNT + 1) as u64)?;
        let b = reply.as_bytes();
        for start in 0..b.len() {
            if !reply.is_char_boundary(start) {
                continue;
            }
            for width in 1..=MAX_REPEAT_BYTES.min((b.len() - start) / REPEAT_COUNT) {
                if !reply.is_char_boundary(start + width) {
                    continue;
                }
                let run = &b[start..start + width];
                if (1..REPEAT_COUNT).all(|n| &b[start + n * width..start + (n + 1) * width] == run)
                {
                    self.stopped = true;
                    return Ok(ReplyDecision::Stop);
                }
            }
        }
        Ok(ReplyDecision::Continue)
    }
}

// Reject by length before scanning/copying strings. Recursion, traversal, sorting and
// canonical output are all bounded independently of the caller's Value allocation.
fn preflight(v: &Value, depth: usize, nodes: &mut usize, bytes: &mut usize) -> Result<(), Refusal> {
    *nodes += 1;
    if depth > MAX_DEPTH || *nodes > MAX_NODES {
        return Err(Refusal::Limit);
    }
    match v {
        Value::String(s) => *bytes = bytes.saturating_add(s.len()),
        Value::Number(n) if n.as_i64().is_none() && n.as_u64().is_none() => {
            return Err(Refusal::InvalidCall);
        }
        Value::Array(a) => {
            if a.len() > MAX_NODES {
                return Err(Refusal::Limit);
            }
            for v in a {
                preflight(v, depth + 1, nodes, bytes)?;
            }
        }
        Value::Object(m) => {
            if m.len() > MAX_NODES {
                return Err(Refusal::Limit);
            }
            for (k, v) in m {
                *bytes = bytes.saturating_add(k.len());
                if *bytes > MAX_CALL_BYTES {
                    return Err(Refusal::Limit);
                }
                preflight(v, depth + 1, nodes, bytes)?;
            }
        }
        _ => {}
    }
    if *bytes > MAX_CALL_BYTES {
        Err(Refusal::Limit)
    } else {
        Ok(())
    }
}
struct Bounded(Vec<u8>);
impl Write for Bounded {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if self.0.len() + b.len() > MAX_CALL_BYTES {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.0.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn canonical(v: &Value, out: &mut Bounded) -> io::Result<()> {
    match v {
        Value::Object(m) => {
            let mut entries: Vec<_> = m.iter().collect();
            entries.sort_unstable_by(|a, b| a.0.cmp(b.0));
            out.write_all(b"{")?;
            for (i, (k, v)) in entries.into_iter().enumerate() {
                if i != 0 {
                    out.write_all(b",")?;
                }
                serde_json::to_writer(&mut *out, k)?;
                out.write_all(b":")?;
                canonical(v, out)?;
            }
            out.write_all(b"}")
        }
        Value::Array(a) => {
            out.write_all(b"[")?;
            for (i, v) in a.iter().enumerate() {
                if i != 0 {
                    out.write_all(b",")?;
                }
                canonical(v, out)?;
            }
            out.write_all(b"]")
        }
        _ => serde_json::to_writer(out, v).map_err(io::Error::other),
    }
}
