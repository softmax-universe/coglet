//! Shared synthetic inbox and transactional native Host for both test targets.
#![allow(dead_code)]
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use coglet_narrator::{CURSOR, DIARY, TRACE, summarization::LEDGER, wake};
use serde_json::{Value, json};
use std::collections::BTreeMap;
pub const SOURCE: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
#[derive(Clone, Default)]
pub struct Overlay {
    pub files: BTreeMap<String, Vec<u8>>,
    pub writes: Vec<String>,
    pub fail: Option<String>,
    /// Encoded `llm-request` bytes the guest staged, in order.
    pub llm: Vec<Vec<u8>>,
    /// Nonzero makes the host refuse every `llm` import (nothing is staged).
    pub llm_result: i32,
}
impl Host for Overlay {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        assert!(
            matches!(op, Operation::Llm),
            "only llm.complete is an effect"
        );
        if self.llm_result == 0 {
            self.llm.push(bytes.to_vec());
        }
        self.llm_result
    }
    fn read_file(&mut self, p: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).cloned())
    }
    fn read_file_range(
        &mut self,
        p: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).map(|b| {
            b.get(offset as usize..)
                .unwrap_or_default()
                .iter()
                .take(limit)
                .copied()
                .collect()
        }))
    }
    fn write_file(&mut self, p: &str, b: &[u8]) -> Result<(), HostError> {
        assert!(
            [CURSOR, DIARY, TRACE, LEDGER].contains(&p)
                || p.starts_with("/data/narrator-out-")
                || p.starts_with("/data/narrator-summary-")
        );
        self.writes.push(p.into());
        if self.fail.as_deref() == Some(p) {
            return Err(HostError::ResourceExhausted);
        }
        self.files.insert(p.into(), b.to_vec());
        Ok(())
    }
}
pub const GATEWAY: &str = "hub:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
pub fn frame(n: u64, command: Value) -> (Event, Vec<u8>) {
    let id = format!("{n:032x}");
    let payload = json!({"version":1,"command":command});
    raw_frame(n, SOURCE, "narrator.command", payload, &id, &id)
}
/// Any inbox row: `sender` is also the embedded event's source, as the runtime guarantees.
pub fn raw_frame(
    n: u64,
    sender: &str,
    kind: &str,
    payload: Value,
    id: &str,
    correlation: &str,
) -> (Event, Vec<u8>) {
    let e = json!({"source":sender,"seq":n,"logical_time":n,"kind":kind,"payload":payload,"correlation_id":correlation});
    let row = json!({"index":n,"id":id,"sender":sender,"event":e});
    let mut bytes = serde_json::to_vec(&row).unwrap();
    bytes.push(b'\n');
    let event = serde_json::from_value(json!({"source":SOURCE,"seq":n,"logical_time":n,"kind":"runtime.inbox","payload":{"index":n,"id":id},"correlation_id":id})).unwrap();
    (event, bytes)
}
pub fn inbox(h: &mut Overlay, n: u64, command: Value) -> Event {
    let (event, bytes) = frame(n, command);
    append(h, event, bytes)
}
pub fn append(h: &mut Overlay, event: Event, bytes: Vec<u8>) -> Event {
    h.files
        .entry("/data/inbox.jsonl".into())
        .or_default()
        .extend(bytes);
    event
}
pub fn run(h: &mut Overlay, events: &[Event]) -> Result<(), HostError> {
    let mut staged = h.clone();
    let result = wake(&mut Context::new(&mut staged, 0, 0, 0), events);
    if result.is_ok() {
        *h = staged;
    }
    result
}
pub fn completion(run: &str, time: u64) -> Value {
    json!({"op":"run_completion","run_id":run,"coglet":"own","outcome":"completed","at_ms":time,"facts":["built synthetic blue moon"]})
}
pub fn compact() -> Value {
    json!({"op":"compact","own":"own","runs_kept":1,"budget":1,"diary_lines":50,"batches":[
        {"run_id":"old","seq":0,"cost":2,"text":"I built a red moon (not blue)."},
        {"run_id":"new","seq":1,"cost":99,"text":"newest batch one"},
        {"run_id":"new","seq":2,"cost":99,"text":"newest batch two"}
    ]})
}
pub fn summarize() -> Value {
    let mut command = compact();
    command["op"] = json!("summarize");
    command["llm_sender"] = json!(GATEWAY);
    command["route"] = json!("narrator");
    command
}
/// An `llm.reply` inbox row at position `n` (its own unique row id).
pub fn reply(
    h: &mut Overlay,
    n: u64,
    sender: &str,
    request_id: &str,
    correlation: &str,
    payload: Value,
) -> Event {
    let mut payload = payload;
    payload["request_id"] = json!(request_id);
    let id = format!("{:032x}", 0xfeed_0000 + n);
    let (event, bytes) = raw_frame(n, sender, "llm.reply", payload, &id, correlation);
    // The runtime's wake names the runtime-owned row; `raw_frame` already built it.
    append(h, event, bytes)
}
pub fn summary_ok(text: &str) -> Value {
    json!({"status":"succeeded","output":{"text":text}})
}
