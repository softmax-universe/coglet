use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use coglet_recall::{
    INBOX, INSTALL, STATE, State,
    commands::{Binding, Install},
    wake,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
pub const SOURCE: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
#[derive(Clone, Default)]
pub struct Local {
    pub files: BTreeMap<String, Vec<u8>>,
    pub writes: usize,
    pub fail_write: bool,
}
impl Host for Local {
    fn call(&mut self, _: Operation, _: &[u8]) -> i32 {
        panic!("adapter/effects forbidden")
    }
    fn read_file(&mut self, p: &str) -> Result<Option<Vec<u8>>, HostError> {
        assert!([INSTALL, INBOX, STATE].contains(&p));
        Ok(self.files.get(p).cloned())
    }
    fn write_file(&mut self, p: &str, b: &[u8]) -> Result<(), HostError> {
        assert_eq!(p, STATE);
        self.writes += 1;
        self.files.insert(p.into(), b.to_vec());
        if self.fail_write {
            Err(HostError::ResourceExhausted)
        } else {
            Ok(())
        }
    }
}
pub fn host() -> Local {
    let install = Install {
        version: 1,
        forgetfulness_permille: 1000,
        baseline_ppm: 300_000,
        cooldown_ms: 86_400_000,
        last_seen: false,
        bindings: BTreeMap::from([(
            SOURCE.into(),
            Binding {
                writer: "synthetic-writer".into(),
                witnesses: vec!["synthetic-reader".into()],
                reader: "synthetic-reader".into(),
            },
        )]),
    };
    Local {
        files: BTreeMap::from([(INSTALL.into(), serde_json::to_vec(&install).unwrap())]),
        ..Local::default()
    }
}
pub fn append(h: &mut Local, command: Value, time: u64) -> Event {
    append_from(h, SOURCE, command, time)
}
pub fn append_from(h: &mut Local, source: &str, command: Value, time: u64) -> Event {
    let bytes = h.files.entry(INBOX.into()).or_default();
    let n = bytes.iter().filter(|b| **b == b'\n').count();
    let id = format!("{n:032x}");
    let row = json!({"index":n,"id":id,"sender":source,"event":{
        "source":source,"seq":n,"logical_time":time,"kind":"recall.command",
        "correlation_id":id,"payload":{"version":1,"command":command}}});
    bytes.extend(serde_json::to_vec(&row).unwrap());
    bytes.push(b'\n');
    serde_json::from_value(json!({"source":source,"seq":n,"logical_time":time,
        "kind":"runtime.inbox","correlation_id":id,"payload":{"index":n,"id":id}}))
    .unwrap()
}
pub fn run(h: &mut Local, events: &[Event]) -> Result<(), HostError> {
    let mut staged = h.clone();
    let result = wake(&mut Context::new(&mut staged, 0, 0, 42), events);
    if result.is_ok() {
        *h = staged;
    }
    result
}
pub fn remember(id: &str, pinned: bool) -> Value {
    json!({"op":"remember","id":id,"text":"synthetic blue moon","tags":[],
        "kind":"episode","weight_permille":1000,"pinned":pinned})
}
pub fn recall() -> Value {
    json!({"op":"recall","text":"blue moon","tags":[],"embedding":null,"seed":42,"limit":8})
}
pub fn state(h: &Local) -> State {
    serde_json::from_slice(&h.files[STATE]).unwrap()
}
