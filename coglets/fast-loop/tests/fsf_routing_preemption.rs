//! FSF-1 acceptance target (spec 2026-12-09, sections 2.4 and 3): routing, <50ms
//! zero-LLM reflex dispatch with remote memory unavailable, single-body lease
//! preemption and tactical-vs-capability escalation. Everything enters through the
//! public guest entry point (`wake`, or the compiled Wasm guest on both engines);
//! effects are recorded by an offline host. No network, provider or ambient clock
//! decides any outcome; the only clock use is the dispatch-latency measurement.
mod support;
use coglet_fast_loop_reference::routing::{Mode, STATE_PATH, State};
use coglet_fast_loop_reference::{AUTHORITY, BODY, COGLET, SLOW, USER, WORLD, live_driver, wake};
use coglet_guest_rust::{Context, Event, Host, HostError, LlmRequest, Operation};
use coglet_types::{Action, Value as Cbor};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};
use support::Overlay;

const INBOX: &str = "/data/inbox.jsonl";
const SAFETY: &str = "/code/live-safety.json";
const MEMORY: &str = "coglet:9999999999999999999999999999999999999999999999999999999999999999";
const BUDGET: Duration = Duration::from_millis(50);

fn cbor(v: &Value) -> Cbor {
    use Cbor::*;
    match v {
        Value::Null => Null,
        Value::Bool(b) => Bool(*b),
        Value::Number(n) => Integer(
            n.as_u64()
                .map_or_else(|| n.as_i64().expect("integer profile").into(), Into::into),
        ),
        Value::String(s) => Text(s.clone()),
        Value::Array(a) => Array(a.iter().map(cbor).collect()),
        Value::Object(m) => Map(m.iter().map(|(k, v)| (Text(k.clone()), cbor(v))).collect()),
    }
}
fn event(source: &str, seq: u64, kind: &str, corr: &str, p: &Value) -> Event {
    let Cbor::Map(m) = cbor(p) else { panic!() };
    Event {
        source: source.into(),
        seq,
        kind: kind.into(),
        logical_time: seq,
        payload: m
            .into_iter()
            .map(|(k, v)| (k.as_text().unwrap().into(), v))
            .collect(),
        correlation_id: corr.into(),
    }
}
fn arg<'a>(a: &'a Action, key: &str) -> &'a str {
    a.args[key].as_text().unwrap()
}
fn kinds(actions: &[Action]) -> Vec<&str> {
    actions.iter().map(|a| a.capability.as_str()).collect()
}
fn find<'a>(actions: &'a [Action], cap: &str) -> &'a Action {
    actions
        .iter()
        .find(|a| a.capability == cap)
        .unwrap_or_else(|| panic!("no {cap} in {:?}", kinds(actions)))
}
fn control<'a>(actions: &'a [Action], kind: &str) -> Option<&'a Action> {
    actions
        .iter()
        .find(|a| a.capability == "slow.control" && arg(a, "kind") == kind)
}
fn is_actuation(a: &Action) -> bool {
    a.capability.starts_with("body.") && a.capability != "body.pause"
}

/// Offline host: records effects, counts every LLM attempt and (optionally) refuses
/// the gateway, and tracks which body actions are physically open.
#[derive(Clone, Default)]
struct Rig {
    step: u64,
    seq: BTreeMap<String, u64>,
    files: BTreeMap<String, Vec<u8>>,
    actions: Vec<Action>,
    requests: Vec<LlmRequest>,
    llm_attempts: usize,
    llm_refused: bool,
    /// Every emitted action in order, across wakes.
    log: Vec<Action>,
    /// Body actions neither terminal nor drained by a pause acknowledgement.
    open: Vec<String>,
    /// "come here" is installed as cursor-preserving (a product binding choice).
    resumable_come: bool,
}
impl Host for Rig {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        match op {
            Operation::Emit => self
                .actions
                .push(coglet_types::decode_typed("common::action", bytes).unwrap()),
            Operation::Llm => {
                self.llm_attempts += 1;
                if self.llm_refused {
                    return 2;
                }
                self.requests
                    .push(coglet_types::decode_typed("abi::llm-request", bytes).unwrap());
            }
            Operation::Timer => {
                coglet_types::decode("abi::timer-request", bytes).unwrap();
            }
            other => panic!("unexpected host operation {other:?}"),
        }
        0
    }
    fn read_file(&mut self, p: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).cloned())
    }
    fn read_file_range(&mut self, p: &str, o: u64, n: usize) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).map(|b| {
            let s = (o as usize).min(b.len());
            b[s..s.saturating_add(n).min(b.len())].to_vec()
        }))
    }
    fn write_file(&mut self, p: &str, b: &[u8]) -> Result<(), HostError> {
        self.files.insert(p.into(), b.into());
        Ok(())
    }
}
impl Rig {
    fn new() -> Self {
        Self::default()
    }
    fn resumable() -> Self {
        Self {
            resumable_come: true,
            ..Self::default()
        }
    }
    fn next_seq(&mut self, source: &str) -> u64 {
        let seq = self.seq.entry(source.into()).or_default();
        *seq += 1;
        *seq
    }
    fn deliver(&mut self, events: &[Event]) -> Vec<Action> {
        self.step += 1;
        let mut overlay = self.clone();
        overlay.actions.clear();
        {
            let mut ctx = Context::new(&mut overlay, self.step, self.step, 42);
            if self.resumable_come {
                let mut router = live_driver();
                router
                    .0
                    .skills
                    .iter_mut()
                    .find(|s| s.trigger == "come here")
                    .unwrap()
                    .preserves_cursor = true;
                router.wake(&mut ctx, events).unwrap();
            } else {
                wake(&mut ctx, events).unwrap();
            }
        }
        let out = overlay.actions.clone();
        *self = overlay;
        for a in &out {
            if is_actuation(a) {
                // Single-body custody: nothing else may still be physically open.
                assert!(
                    self.open.is_empty(),
                    "overlapping body actuation: {} while {:?} open",
                    a.capability,
                    self.open
                );
                self.open.push(a.id.clone());
            } else if a.capability == "body.pause" {
                self.open.push(a.id.clone());
            }
            self.log.push(a.clone());
        }
        out
    }
    fn send(&mut self, source: &str, kind: &str, p: Value) -> Vec<Action> {
        let seq = self.next_seq(source);
        let corr = format!("{:032x}", self.step + 1);
        let e = event(source, seq, kind, &corr, &p);
        self.deliver(&[e])
    }
    /// Appends an authenticated row to the runtime inbox and wakes on it.
    fn inbox(&mut self, source: &str, kind: &str, corr: &str, p: Value) -> Vec<Action> {
        let seq = self.next_seq(source);
        let bytes = self.files.entry(INBOX.into()).or_default();
        let index = bytes.iter().filter(|b| **b == b'\n').count() as u64;
        let id = format!("{:032x}", index + 100);
        let row = json!({"index":index,"id":id,"sender":source,"event":{"source":source,
            "seq":seq,"kind":kind,"logical_time":self.step,"correlation_id":corr,"payload":p}});
        bytes.extend(serde_json::to_vec(&row).unwrap());
        bytes.push(b'\n');
        let n = self.next_seq(COGLET);
        let wake = event(
            COGLET,
            n,
            "runtime.inbox",
            corr,
            &json!({"index":index,"id":id}),
        );
        self.deliver(&[wake])
    }
    /// The body adapter's terminal receipt for `a`; a pause receipt drains the body.
    fn receipt(&mut self, a: &Action, status: &str, result: Value) -> Vec<Action> {
        if a.capability == "body.pause" {
            if status == "succeeded" {
                self.open.clear();
            } else {
                self.open.retain(|id| id != &a.id);
            }
        } else {
            self.open.retain(|id| id != &a.id);
        }
        let p = if status == "succeeded" {
            json!({"id":a.id,"correlation_id":a.correlation_id,"status":status,"result":result})
        } else {
            json!({"id":a.id,"correlation_id":a.correlation_id,"status":status,"error":result})
        };
        self.inbox(BODY, "action.outcome", &a.correlation_id.clone(), p)
    }
    fn done(&mut self, a: &Action) -> Vec<Action> {
        let position = self.seq.get(BODY).copied().unwrap_or(0) + 1;
        self.receipt(
            a,
            "succeeded",
            json!({"state":{"position":position,"stop":true,"hazard":true,"come here":true,"wait":true}}),
        )
    }
    fn ack(&mut self, pause: &Action) -> Vec<Action> {
        let lease = self.state().lease;
        self.receipt(pause, "succeeded", json!({"paused":true,"lease":lease}))
    }
    fn state(&self) -> State {
        serde_json::from_slice(&self.files[STATE_PATH]).unwrap()
    }
    /// Starts mission "build" and submits its first `advance` step: returns (lease, flight).
    fn working(&mut self) -> (u64, Action) {
        self.send(SLOW, "slow.start", json!({"mission":"build"}));
        let lease = self.state().lease;
        (lease, self.step_of(lease, 1))
    }
    fn step_of(&mut self, lease: u64, step: u64) -> Action {
        let a = self.send(
            SLOW,
            "slow.step",
            json!({"lease":lease,"mission":"build","step":step,"skill":"advance"}),
        );
        assert_eq!(kinds(&a), ["body.advance"], "step {step} must actuate");
        a[0].clone()
    }
    fn bodies(&self) -> Vec<&str> {
        self.log
            .iter()
            .filter(|a| a.capability.starts_with("body."))
            .map(|a| a.capability.as_str())
            .collect()
    }
}

fn safety_config() -> Vec<u8> {
    // Remote memory is configured (authority + coworld) but never answers: there is
    // no `memory.snapshot` in any scenario, i.e. the memory transport is unavailable.
    serde_json::to_vec(&json!({"memory":MEMORY,"coworld":"a","skills":{"advance":
        {"version":1,"delta":{"world":{"predicate":"Equals","pointer":"/position","value":1},
        "evidence":{"placed":1}}}}}))
    .unwrap()
}

#[path = "fsf_routing/compiled.rs"]
mod compiled;
#[path = "fsf_routing/escalation.rs"]
mod escalation;
#[path = "fsf_routing/preemption.rs"]
mod preemption;
#[path = "fsf_routing/routing.rs"]
mod routing;
