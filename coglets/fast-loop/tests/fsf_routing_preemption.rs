//! FSF-1 acceptance target (spec 2026-12-09, sections 2.4 and 3): routing, <50ms
//! zero-LLM reflex dispatch with remote memory unavailable, single-body lease
//! preemption and tactical-vs-capability escalation. Everything enters through the
//! public guest entry point (`wake`, or the compiled Wasm guest on both engines);
//! effects are recorded by an offline host. No network, provider or ambient clock
//! decides any outcome; the only clock use is the dispatch-latency measurement.
mod support;
use coglet_engine::{Engine, Instance, Limits, StepInput};
use coglet_engine_wamr::Wamr;
use coglet_engine_wasmtime::Wasmtime;
use coglet_fast_loop_reference::routing::{Mode, STATE_PATH, State};
use coglet_fast_loop_reference::{AUTHORITY, BODY, COGLET, SLOW, USER, WORLD, live_driver, wake};
use coglet_guest_rust::{Context, Event, Host, HostError, LlmRequest, Operation};
use coglet_types::{Action, Value as Cbor};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    process::Command,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use support::Overlay;

const INBOX: &str = "/data/inbox.jsonl";
const SAFETY: &str = "/code/live-safety.json";
const MEMORY: &str = "coglet:9999999999999999999999999999999999999999999999999999999999999999";
const BUDGET: Duration = Duration::from_millis(50);
static ENGINE_LOCK: Mutex<()> = Mutex::new(());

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

/// Compiled guest (same transform as the replay target) for the live Wasm entry.
fn wasm() -> &'static [u8] {
    static WASM: OnceLock<Vec<u8>> = OnceLock::new();
    WASM.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let target = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("target"))
            .join("fast-loop-guest");
        let status = Command::new("cargo")
            .current_dir(&root)
            .args([
                "rustc",
                "--locked",
                "-p",
                "coglet-fast-loop-reference",
                "--lib",
                "--release",
                "--target",
                "wasm32-wasip1",
                "-j",
                "8",
                "--",
                "-C",
                "link-arg=--max-memory=16777216",
            ])
            .env("CARGO_TARGET_DIR", &target)
            .status()
            .expect("cargo and wasm32-wasip1 toolchain are required");
        assert!(status.success(), "compile reference guest");
        let original =
            std::fs::read(target.join("wasm32-wasip1/release/coglet_fast_loop_reference.wasm"))
                .unwrap();
        coglet_transform::rewrite::rewrite(
            &original,
            &coglet_transform::rewrite::Pins {
                max_bytes: 8 * 1024 * 1024,
                max_ops: 5_000_000,
                ..Default::default()
            },
        )
        .expect("R3 transform")
        .output
    })
}
fn safety_config() -> Vec<u8> {
    // Remote memory is configured (authority + coworld) but never answers: there is
    // no `memory.snapshot` in any scenario, i.e. the memory transport is unavailable.
    serde_json::to_vec(&json!({"memory":MEMORY,"coworld":"a","skills":{"advance":
        {"version":1,"delta":{"world":{"predicate":"Equals","pointer":"/position","value":1},
        "evidence":{"placed":1}}}}}))
    .unwrap()
}
/// One compiled-guest wake of `events` on a fresh instance: (emitted actions, handle time,
/// LLM import attempts including refused ones, any non-emit/non-llm import).
fn compiled<E: Engine>(
    engine: E,
    files: &BTreeMap<String, Vec<u8>>,
    events: &[Value],
    run: impl FnOnce(
        E::Instance,
        StepInput,
        &mut Overlay,
        &std::cell::Cell<Instant>,
    ) -> coglet_engine::StepOutcome,
) -> (Vec<Action>, Duration, usize) {
    let limits = || Limits {
        compute_mode: engine.metadata().compute_mode.into(),
        compute: 100_000_000,
        memory_pages: 256,
        host_bytes: 4 * 1024 * 1024,
        runtime_bytes: 64 * 1024 * 1024,
        stack_bytes: 1024 * 1024,
        deadline: Instant::now() + Duration::from_secs(10),
    };
    let module = engine.load(wasm(), &limits()).expect("qualified guest");
    let batch = cbor(&Value::Array(events.to_vec()));
    let input = StepInput {
        events: coglet_types::encode("hub::hub-event-batch", &batch).unwrap(),
        step: 1,
        logical_time: 1,
        seed: 42,
    };
    let instance = engine.instantiate(&module, limits()).unwrap();
    // The gateway is refused: any LLM attempt is counted and would fail the wake.
    let mut host = Overlay::new(files.clone(), true);
    let start = std::cell::Cell::new(Instant::now());
    let outcome = run(instance, input, &mut host, &start);
    let elapsed = start.get().elapsed();
    assert_eq!(outcome.result, Ok(()), "{:?}", host.calls);
    let actions = host
        .calls
        .iter()
        .map(|c| {
            assert_eq!(c["op"], "emit", "reflex path used import {c}");
            let hex = c["argument_hex"].as_str().unwrap();
            let bytes: Vec<u8> = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect();
            coglet_types::decode_typed("common::action", &bytes).unwrap()
        })
        .collect();
    (actions, elapsed, host.llm_attempts)
}
fn wire(source: &str, kind: &str, p: Value) -> Value {
    json!({"source":source,"seq":1,"kind":kind,"logical_time":1,"payload":p,
        "correlation_id":"00000000000000000000000000000001"})
}

#[test]
fn compiled_guest_stop_and_hazard_reflexes_dispatch_under_50ms_with_zero_llm_and_memory_down() {
    let manifest: Value = serde_json::from_str(include_str!("../manifest.json")).unwrap();
    let wall = Duration::from_micros(manifest["budgets"]["wall_time_us"].as_u64().unwrap());
    assert_eq!(wall, BUDGET, "manifest pins the 50ms dispatch budget");
    let _lock = ENGINE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut configured = BTreeMap::new();
    configured.insert(SAFETY.to_string(), safety_config());
    let cases = [
        (
            "stop",
            wire(USER, "user.request", json!({"intent":"stop"})),
            "body.stop",
        ),
        (
            "hazard",
            wire(WORLD, "world.observation", json!({"reflex":"hazard"})),
            "body.avoid",
        ),
    ];
    let mut measured = 0;
    // Both with and without a memory binding; neither ever receives a snapshot.
    for files in [BTreeMap::new(), configured] {
        for (name, ev, cap) in &cases {
            let runs: Vec<(Vec<Action>, Duration, usize)> = vec![
                // WAMR's handle also performs lazy native module loading. The
                // entry fence starts before the first guest instruction, excluding
                // admission/setup, never guest initialization or dispatch work.
                compiled(
                    Wamr::interpreter(),
                    &files,
                    std::slice::from_ref(ev),
                    |i, input, host, start| {
                        i.handle_at_entry(input, host, || {
                            start.set(Instant::now());
                            Ok::<_, std::convert::Infallible>(())
                        })
                        .unwrap()
                    },
                ),
                compiled(
                    Wasmtime::default(),
                    &files,
                    std::slice::from_ref(ev),
                    |i, input, host, _| i.handle(input, host),
                ),
            ];
            for (engine, (actions, elapsed, llm)) in ["wamr", "wasmtime"].into_iter().zip(runs) {
                eprintln!("fsf-1 {name} {engine} handle {elapsed:?}");
                assert_eq!(kinds(&actions), [*cap], "{name} must dispatch locally");
                assert_eq!(llm, 0, "{name}: zero LLM calls");
                assert!(
                    actions.iter().all(|a| !a.capability.starts_with("memory.")
                        && a.capability != "slow.route"
                        && a.capability != "llm.complete"),
                    "{name}: no remote memory or Slow Loop dependency"
                );
                assert!(
                    elapsed < BUDGET,
                    "{name}: dispatch {elapsed:?} >= {BUDGET:?}"
                );
                measured += 1;
            }
        }
    }
    assert_eq!(measured, 8);
}

#[test]
fn stop_reflex_dispatches_locally_under_50ms_while_memory_transport_is_unavailable() {
    for configured in [false, true] {
        let mut r = Rig::new();
        r.llm_refused = true; // injected-unavailable remote/LLM transport
        if configured {
            r.files.insert(SAFETY.into(), safety_config());
        }
        let start = Instant::now();
        let a = r.send(USER, "user.request", json!({"intent":"stop"}));
        let elapsed = start.elapsed();
        assert_eq!(kinds(&a), ["body.stop"], "configured={configured}");
        assert!(elapsed < BUDGET, "dispatch took {elapsed:?}");
        assert_eq!(r.llm_attempts, 0, "reflex never attempts an LLM call");
        assert_eq!(r.state().mode, Mode::Reflex);
    }
}

#[test]
fn novel_multi_step_intent_goes_to_slow_loop_without_body_action_or_factory_ticket() {
    // Concierge path: one gateway request, then an acknowledged Slow handoff.
    let mut r = Rig::new();
    let a = r.send(
        USER,
        "user.request",
        json!({"intent":"build a two storey house, then add a door and a roof"}),
    );
    // The human-turn notification resets Face's Words budget; it does not
    // actuate the body or route work before the concierge has replied.
    assert_eq!(kinds(&a), ["face.human_turn"]);
    assert!(r.bodies().is_empty(), "no local actuation for novel work");
    assert_eq!((r.llm_attempts, r.requests.len()), (1, 1));
    let req = r.requests[0].clone();
    let decision = json!({"face_reply":{"kind":"ack","text":"On it."},
        "route_slow":{"mode":"start","intent":"Build a house","context_hint":"two storeys"}});
    let reply = json!({"status":"succeeded","request_id":req.id,
        "output":{"text":decision.to_string()}});
    let a = r.inbox(AUTHORITY, "llm.reply", &req.correlation_id, reply);
    assert_eq!(kinds(&a), ["face.say", "slow.route"]);
    assert_eq!(arg(&a[1], "mode"), "start");
    assert_eq!(arg(&a[1], "reason"), "concierge");
    assert!(r.bodies().is_empty());
    // Observation without an installed reflex is routed straight to Slow Loop.
    let a = r.send(WORLD, "world.observation", json!({"state":{"position":3}}));
    assert_eq!(kinds(&a), ["slow.route"]);
    assert_eq!(arg(&a[0], "reason"), "novel_or_multistep");
    assert!(r.bodies().is_empty());
    assert_eq!(r.state().mode, Mode::Idle);
    // Gateway unavailable: bounded fallback, still no body action and no panic.
    let mut down = Rig::new();
    down.llm_refused = true;
    let a = down.send(
        USER,
        "user.request",
        json!({"intent":"survey the cave system"}),
    );
    assert_eq!(kinds(&a), ["face.human_turn", "face.say"]);
    assert!(down.bodies().is_empty());
    assert!(
        [&r, &down]
            .iter()
            .all(|r| r.log.iter().all(|a| a.capability != "feature.request"))
    );
}

#[test]
fn come_here_during_active_slow_action_pauses_before_reflex_with_no_body_overlap_then_reports_preempted()
 {
    // Default installed binding: `come here` is not cursor-preserving.
    let mut r = Rig::new();
    let (lease, work) = r.working();
    assert_eq!(r.open.as_slice(), std::slice::from_ref(&work.id));
    let a = r.send(USER, "user.request", json!({"intent":"come here"}));
    // Pause and fence are staged; the reflex is NOT actuated while work is open.
    assert_eq!(kinds(&a), ["slow.control", "body.pause"]);
    assert_eq!(arg(&a[0], "kind"), "pause");
    assert_eq!(r.state().mode, Mode::Pausing);
    assert!(r.state().lease > lease, "pause fences every queued step");
    assert_eq!(arg(find(&a, "body.pause"), "action_id"), work.id);
    // A queued Slow Loop step cannot actuate while the body is being fenced.
    let late = r.send(
        SLOW,
        "slow.step",
        json!({"lease":lease,"mission":"build","step":2,"skill":"advance"}),
    );
    assert!(late.iter().all(|a| !is_actuation(a)), "{:?}", kinds(&late));
    // Only the acknowledged fence releases the reflex; then exactly one actuation.
    let reflex = r.ack(&a[1]);
    assert_eq!(kinds(&reflex), ["body.come"]);
    assert!(r.open == [reflex[0].id.clone()], "only the reflex is open");
    // The preempted action's late receipt cannot advance the cursor or act.
    assert!(r.done(&work).is_empty());
    let end = r.done(&reflex[0]);
    let preempted = control(&end, "preempted").expect("reported to Slow Loop for reconciliation");
    assert_eq!(arg(preempted, "kind"), "preempted");
    assert_eq!((r.state().mode, r.state().cursor), (Mode::Idle, None));
    assert!(r.open.is_empty());
    // Order: pause control, pause fence, then and only then the reflex.
    let order: Vec<_> = r.log.iter().map(|a| a.capability.as_str()).collect();
    let at = |cap| order.iter().position(|c| *c == cap).unwrap();
    assert!(at("slow.control") < at("body.pause") && at("body.pause") < at("body.come"));
    assert_eq!(r.bodies(), ["body.advance", "body.pause", "body.come"]);
    assert_eq!(r.llm_attempts, 0);
}

#[test]
fn come_here_resumes_only_from_last_verified_step_else_reports_preempted() {
    // Verified step 1, then `come here` (cursor-preserving binding): resume from step 1.
    let mut r = Rig::resumable();
    let (lease, work) = r.working();
    r.done(&work);
    assert_eq!(r.state().cursor.unwrap().verified_step, 1);
    let a = r.send(USER, "user.request", json!({"intent":"come here"}));
    assert_eq!(kinds(&a), ["slow.control", "body.pause"]);
    let reflex = r.ack(&a[1]);
    assert_eq!(kinds(&reflex), ["body.come"]);
    let end = r.done(&reflex[0]);
    assert_eq!(
        arg(control(&end, "resume_available").unwrap(), "kind"),
        "resume_available"
    );
    assert_eq!(r.state().mode, Mode::Paused);
    let paused = r.state().lease;
    // A stale lease or a wrong verified step is refused and nothing actuates.
    for (l, v) in [(lease, 1), (paused, 0), (paused, 2)] {
        let a = r.send(
            SLOW,
            "slow.resume",
            json!({"lease":l,"mission":"build","verified_step":v}),
        );
        assert_eq!(kinds(&a), ["slow.route"], "lease {l} step {v}");
        assert_eq!(r.state().mode, Mode::Paused);
    }
    let a = r.send(
        SLOW,
        "slow.resume",
        json!({"lease":paused,"mission":"build","verified_step":1}),
    );
    assert_eq!(kinds(&a), ["slow.control"]);
    assert_eq!(arg(&a[0], "kind"), "resume");
    let resumed = r.state().lease;
    assert!(resumed > paused && r.state().mode == Mode::Slow);
    // Replaying the verified step is refused; the next step continues the mission.
    let again = r.send(
        SLOW,
        "slow.step",
        json!({"lease":resumed,"mission":"build","step":1,"skill":"advance"}),
    );
    assert_eq!(kinds(&again), ["slow.route"]);
    let next = r.step_of(resumed, 2);
    r.done(&next);
    assert_eq!(r.state().cursor.unwrap().verified_step, 2);

    // Step 2 still unverified when `come here` lands: never resumable, even when preserving.
    let mut r = Rig::resumable();
    let (_, work) = r.working();
    let a = r.send(USER, "user.request", json!({"intent":"come here"}));
    assert!(r.state().cursor.unwrap().uncertain);
    let reflex = r.ack(&a[1]);
    assert_eq!(kinds(&reflex), ["body.come"]);
    let end = r.done(&reflex[0]);
    assert!(control(&end, "resume_available").is_none());
    assert!(control(&end, "preempted").is_some());
    assert_eq!((r.state().mode, r.state().cursor), (Mode::Idle, None));
    assert!(r.done(&work).is_empty(), "late receipt is inert");
    assert!(r.open.is_empty());

    // An unconfirmed fence is reported as preempted, and the reflex never actuates.
    let mut r = Rig::new();
    let (_, work) = r.working();
    let a = r.send(USER, "user.request", json!({"intent":"come here"}));
    let out = r.receipt(
        &a[1],
        "failed",
        json!({"code":"conflict","message":"busy","retryable":true}),
    );
    assert!(r.bodies().iter().all(|c| *c != "body.come"));
    assert_eq!(
        control(&out, "preempted").map(|a| arg(a, "kind")),
        Some("preempted")
    );
    assert!(out.iter().any(|a| a.capability == "slow.route"));
    assert_eq!(
        r.open.as_slice(),
        std::slice::from_ref(&work.id),
        "old action is still open: body not released"
    );
}

#[test]
fn higher_priority_stop_replaces_queued_reflex_but_actuates_once_after_one_fence() {
    let mut r = Rig::new();
    let (_, work) = r.working();
    let a = r.send(USER, "user.request", json!({"intent":"come here"}));
    assert_eq!(kinds(&a), ["slow.control", "body.pause"]);
    // `stop` outranks `come here` while the same fence is outstanding: no second pause.
    let b = r.send(USER, "user.request", json!({"intent":"stop"}));
    assert!(
        b.iter()
            .all(|a| a.capability != "body.pause" && !is_actuation(a))
    );
    let c = r.ack(&a[1]);
    assert_eq!(kinds(&c), ["body.stop"]);
    r.done(&c[0]);
    assert!(r.done(&work).is_empty());
    assert_eq!(r.bodies(), ["body.advance", "body.pause", "body.stop"]);
    assert_eq!(r.state().mode, Mode::Idle);
}

#[test]
fn tactical_failures_recover_in_slow_loop_and_never_file_factory_tickets() {
    for reason in ["out_of_reach", "occupied", "missing_materials", "other"] {
        let mut r = Rig::new();
        for n in 0..5 {
            let a = r.send(
                WORLD,
                "world.surprise",
                json!({"reason":reason,"key":"place"}),
            );
            assert_eq!(kinds(&a), ["slow.route"], "{reason} #{n}");
            assert_eq!(arg(&a[0], "reason"), "tactical_recovery");
        }
        assert!(r.log.iter().all(|a| a.capability != "feature.request"
            && a.capability != "ticket.submit"
            && !a.capability.starts_with("optimizer.")));
        assert_eq!(
            r.state().mode,
            Mode::Idle,
            "tactical failure never grabs the body"
        );
    }
    // A refused in-flight step (occupied) is verified against the receipt, reported to
    // Slow Loop for tactical recovery, forbids the identical retry, and files no ticket.
    let mut r = Rig::new();
    let (lease, work) = r.working();
    let out = r.receipt(
        &work,
        "failed",
        json!({"code":"conflict","message":"occupied","retryable":true}),
    );
    assert_eq!(
        kinds(&out),
        ["slow.route", "surprise.record", "slow.control"]
    );
    assert_eq!(arg(&out[0], "reason"), "tactical_recovery");
    assert_eq!(arg(&out[2], "kind"), "preempted");
    assert!(r.log.iter().all(|a| a.capability != "feature.request"));
    assert_eq!(r.state().mode, Mode::Idle);
    assert!(lease > 0 && r.open.is_empty());
}

#[test]
fn missing_op_or_skill_files_one_feature_request_for_optimizer_ticketing() {
    for reason in ["missing_op", "missing_skill"] {
        let mut r = Rig::new();
        let first = r.send(
            WORLD,
            "world.surprise",
            json!({"reason":reason,"key":"mc.place"}),
        );
        assert_eq!(kinds(&first), ["feature.request"], "{reason}");
        assert_eq!(arg(&first[0], "reason"), reason);
        assert_eq!(arg(&first[0], "key"), "mc.place");
        // Deduplicated per identity: repeats stay tactical, new keys file anew.
        let again = r.send(
            WORLD,
            "world.surprise",
            json!({"reason":reason,"key":"mc.place"}),
        );
        assert_eq!(kinds(&again), ["slow.route"]);
        let other = r.send(
            WORLD,
            "world.surprise",
            json!({"reason":reason,"key":"mc.dig"}),
        );
        assert_eq!(kinds(&other), ["feature.request"]);
        // The Fast Loop only requests; ticketing is the Optimizer's, never emitted here.
        assert!(
            r.log
                .iter()
                .all(|a| a.capability != "ticket.submit" && !is_actuation(a))
        );
    }
    // A Slow Loop step naming an uninstalled skill is a missing skill, not a retry.
    let mut r = Rig::new();
    r.send(SLOW, "slow.start", json!({"mission":"build"}));
    let lease = r.state().lease;
    let a = r.send(
        SLOW,
        "slow.step",
        json!({"lease":lease,"mission":"build","step":1,"skill":"mc.place_roof"}),
    );
    assert_eq!(kinds(&a), ["feature.request", "slow.control", "slow.route"]);
    assert_eq!(arg(&a[0], "reason"), "missing_skill");
    assert_eq!(arg(&a[0], "key"), "mc.place_roof");
    assert_eq!(arg(&a[1], "kind"), "not_entered");
    assert!(r.bodies().is_empty());
    // Three same-key policy surprises are the only other structural trigger.
    let mut r = Rig::new();
    let outs: Vec<_> = (0..3)
        .map(|_| {
            r.send(
                WORLD,
                "world.surprise",
                json!({"reason":"policy_surprise","key":"k"}),
            )
        })
        .map(|a| kinds(&a).join(","))
        .collect();
    assert_eq!(outs, ["slow.route", "slow.route", "feature.request"]);
}
#[test]
fn unavailable_memory_does_not_bypass_bound_reflex_or_ordinary_skill_checks() {
    for (trigger, binding) in [
        ("stop", "stop"),
        ("advance", "advance"),
        ("advance", "stop"),
    ] {
        let mut r = Rig::new();
        let mut config: Value = serde_json::from_slice(&safety_config()).unwrap();
        let spec = config["skills"]["advance"].clone();
        config["skills"] = json!({binding:spec});
        r.files
            .insert(SAFETY.into(), serde_json::to_vec(&config).unwrap());
        let out = r.send(USER, "user.request", json!({"intent":trigger}));
        assert_eq!(kinds(&out), ["slow.route"], "{trigger}/{binding}");
        assert!(r.bodies().is_empty());
        assert_eq!(r.llm_attempts, 0);
    }
}
