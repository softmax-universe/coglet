#![allow(dead_code)]
//! Public guest-channel tests: scripted inputs only, no provider or wall clock.
use coglet_fast_loop_reference::{AUTHORITY, COGLET, attention::*, wake};
use coglet_guest_rust::{Action, Context, Event, Host, HostError, LlmRequest, Operation};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const MEMORY: &str = "surface:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
fn f(s: &str) -> Fragment {
    Fragment {
        text: s.into(),
        tokens: s.len() as u64,
    }
}
fn config(memory: bool) -> Config {
    Config {
        system: f("SYSTEM\n"),
        presence: f("PRESENCE\n"),
        limits: Limits {
            recent_us: 24_000_000,
            recent_bytes: 512,
            recent_tokens: 512,
            recent_max: 24,
            notes_max: 3,
            note_bytes: 64,
            note_tokens: 64,
        },
        memory: memory.then(|| MemoryBinding {
            source: MEMORY.into(),
            scope: "attention.note".into(),
        }),
        router: false,
    }
}
#[derive(Clone, Default)]
struct Rig {
    files: BTreeMap<String, Vec<u8>>,
    effects: Vec<Action>,
    step: u64,
    rows: u64,
    refuse: bool,
    requests: Vec<LlmRequest>,
    trace: Vec<(u64, String, String, Value, String)>,
    actions: Vec<String>,
}
impl Host for Rig {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        match op {
            Operation::Llm => {
                self.requests
                    .push(coglet_types::decode_typed("abi::llm-request", bytes).unwrap());
                return 0;
            }
            Operation::Timer => return 0,
            _ => assert_eq!(op, Operation::Emit),
        }
        let action: Action = coglet_types::decode_typed("common::action", bytes).unwrap();
        if action.capability == "memory.write" && self.refuse {
            return 3;
        }
        self.effects.push(action);
        0
    }
    fn read_file(&mut self, p: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).cloned())
    }
    fn read_file_range(
        &mut self,
        p: &str,
        off: u64,
        n: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).map(|b| {
            let start = (off as usize).min(b.len());
            b[start..(start + n).min(b.len())].to_vec()
        }))
    }
    fn write_file(&mut self, p: &str, b: &[u8]) -> Result<(), HostError> {
        self.files.insert(p.into(), b.into());
        Ok(())
    }
}
impl Rig {
    fn new(memory: bool) -> Self {
        let mut rig = Self::default();
        rig.files
            .insert(CONFIG.into(), serde_json::to_vec(&config(memory)).unwrap());
        rig
    }
    fn input(
        &mut self,
        now: u64,
        source: &str,
        kind: &str,
        payload: Value,
        correlation: Option<String>,
    ) -> Vec<Output> {
        self.step += 1;
        let index = self.rows;
        self.rows += 1;
        let id = format!("{index:032x}");
        let correlation = correlation.unwrap_or_else(|| format!("{:032x}", self.step));
        self.trace.push((
            now,
            source.into(),
            kind.into(),
            payload.clone(),
            correlation.clone(),
        ));
        let row = json!({"index":index,"id":id,"sender":source,"event":{"source":source,"seq":self.step,
            "kind":kind,"logical_time":now,"correlation_id":correlation,"payload":payload}});
        let bytes = self.files.entry("/data/inbox.jsonl".into()).or_default();
        bytes.extend(serde_json::to_vec(&row).unwrap());
        bytes.push(b'\n');
        let event = json!({"kind":"runtime.inbox","source":COGLET,
            "seq":self.step,"logical_time":now,"correlation_id":correlation,
            "payload":{"index":index,"id":id}});
        self.effects.clear();
        let step = self.step;
        let e: Event = serde_json::from_value(event).unwrap();
        wake(&mut Context::new(self, step, now, 42), &[e]).unwrap();
        self.actions.push(format!("{:?}", self.effects));
        self.outputs()
    }
    fn outputs(&self) -> Vec<Output> {
        self.files
            .get(OUTPUT)
            .map(|b| serde_json::from_slice(b).unwrap())
            .unwrap_or_default()
    }
    fn command(&mut self, now: u64, input: Input) -> Output {
        self.input(
            now,
            AUTHORITY,
            "attention.command",
            serde_json::to_value(input).unwrap(),
            None,
        )
        .pop()
        .unwrap()
    }
    fn event(&mut self, now: u64, s: &str) -> u64 {
        match self.command(
            now,
            Input::Event {
                fragment: f(s),
                completed: true,
            },
        ) {
            Output::Event { seq } => seq,
            o => panic!("{o:?}"),
        }
    }
    fn begin(&mut self, now: u64) -> u64 {
        match self.command(now, Input::Begin) {
            Output::Summarize { generation, .. } => generation,
            o => panic!("{o:?}"),
        }
    }
    fn note(&mut self, now: u64, generation: u64) -> Output {
        self.command(
            now,
            Input::Note {
                generation,
                fragment: f(&format!("NOTE {generation}\n")),
            },
        )
    }
    fn state(&self) -> Attention {
        serde_json::from_slice::<Value>(&self.files[STATE])
            .map(|v| serde_json::from_value(v["attention"].clone()).unwrap())
            .unwrap()
    }
    fn ack(&mut self, now: u64, a: &Action, source: &str, success: bool) {
        let mut payload = json!({"id":a.id,"status":if success {"succeeded"} else {"failed"},"correlation_id":a.correlation_id});
        if success {
            payload["result"] = json!({});
        } else {
            payload["error"] = json!({"code":"resource_exhausted","message":"offline"});
        }
        self.input(
            now,
            source,
            "action.outcome",
            payload,
            Some(a.correlation_id.clone()),
        );
    }
}

#[test]
fn heard_only_notes_presence_bounds_and_frozen_actions() {
    fn trace() -> Rig {
        let mut r = Rig::new(false);
        r.files.insert(
            "/code/attention-face.json".into(),
            br#"{"enabled":true}"#.to_vec(),
        );
        r.event(1, "RAW PRIVATE CANARY");
        let first = r.effects.clone();
        assert_eq!(first.len(), 1);
        r.command(2, Input::Prompt);
        assert!(r.effects.is_empty());
        let g = r.begin(3);
        r.command(
            4,
            Input::Note {
                generation: g,
                fragment: f("PRIVATE THOUGHT"),
            },
        );
        assert!(r.effects.is_empty());
        r.event(5, "heard");
        let g = r.begin(6);
        r.command(
            7,
            Input::HeardNote {
                generation: g,
                fragment: f("PUBLIC NOTE"),
            },
        );
        let a = r.effects.last().unwrap();
        assert_eq!(a.capability, "face.attention_summary");
        let text = a.args["summary"].as_text().unwrap();
        assert!(text.contains("PUBLIC NOTE"));
        assert!(!text.contains("PRIVATE"));
        assert!(!text.contains("SYSTEM"));
        r.command(
            8,
            Input::Presence {
                fragment: Fragment {
                    text: "é\"".repeat(2000),
                    tokens: 100,
                },
            },
        );
        let text = r.effects[0].args["summary"].as_text().unwrap();
        assert!(text.len() <= 2048);
        serde_json::from_str::<Value>(text).unwrap();
        r.command(9, Input::Prompt);
        assert!(r.effects.is_empty());
        r
    }
    let a = trace();
    let b = trace();
    assert_eq!(a.files, b.files);
    assert_eq!(format!("{:?}", a.actions), format!("{:?}", b.actions));
    let mut disabled = Rig::new(false);
    disabled.event(1, "heard");
    assert!(disabled.effects.is_empty());
    let state = String::from_utf8(disabled.files[STATE].clone()).unwrap();
    for field in ["\"heard\"", "projected", "presence_updated"] {
        assert!(!state.contains(field), "{field}");
    }
}
