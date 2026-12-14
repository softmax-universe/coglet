//! Shared synthetic inbox and transactional native Host for both test targets.
#![allow(dead_code)]
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use coglet_narrator::{CURSOR, DIARY, TRACE, wake};
use serde_json::{Value, json};
use std::collections::BTreeMap;
pub const SOURCE: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
#[derive(Clone, Default)]
pub struct Overlay {
    pub files: BTreeMap<String, Vec<u8>>,
    pub writes: Vec<String>,
    pub fail: Option<String>,
}
impl Host for Overlay {
    fn call(&mut self, _: Operation, _: &[u8]) -> i32 {
        panic!("no effects")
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
        assert!([CURSOR, DIARY, TRACE].contains(&p) || p.starts_with("/data/narrator-out-"));
        self.writes.push(p.into());
        if self.fail.as_deref() == Some(p) {
            return Err(HostError::ResourceExhausted);
        }
        self.files.insert(p.into(), b.to_vec());
        Ok(())
    }
}
pub fn frame(n: u64, command: Value) -> (Event, Vec<u8>) {
    let id = format!("{n:032x}");
    let e = json!({"source":SOURCE,"seq":n,"logical_time":n,"kind":"narrator.command","payload":{"version":1,"command":command},"correlation_id":id});
    let row = json!({"index":n,"id":id,"sender":SOURCE,"event":e});
    let mut bytes = serde_json::to_vec(&row).unwrap();
    bytes.push(b'\n');
    let event = serde_json::from_value(json!({"source":SOURCE,"seq":n,"logical_time":n,"kind":"runtime.inbox","payload":{"index":n,"id":id},"correlation_id":id})).unwrap();
    (event, bytes)
}
pub fn inbox(h: &mut Overlay, n: u64, command: Value) -> Event {
    let (event, bytes) = frame(n, command);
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
