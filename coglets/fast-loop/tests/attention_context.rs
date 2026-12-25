//! Public guest-channel tests: scripted inputs only, no provider or wall clock.
use coglet_fast_loop_reference::{AUTHORITY, COGLET, USER, attention::*, wake};
use coglet_guest_rust::{Action, Context, Event, Host, HostError, LlmRequest, Operation};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::rc::Rc;

#[path = "attention_context/compiled.rs"]
mod compiled;
mod support;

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
    /// Wakes run in this compiled guest instead of the native test host.
    guest: Option<Rc<compiled::Guest>>,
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
        if let Some(guest) = self.guest.clone() {
            guest.wake(self, step, now, event);
        } else {
            let e: Event = serde_json::from_value(event).unwrap();
            wake(&mut Context::new(self, step, now, 42), &[e]).unwrap();
        }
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
fn late_and_duplicate_note_only_reset_completed_snapshot() {
    let mut rig = Rig::new(false);
    rig.event(1, "old\n");
    let generation = rig.begin(2);
    let later = rig.event(3, "later\n");
    assert_eq!(rig.note(4, generation), Output::Noted { generation });
    assert_eq!(rig.state().recent_sequences(), vec![later]);
    let bytes = rig.state().encode();
    assert_eq!(rig.note(4, generation), Output::Ignored);
    assert_eq!(rig.state().encode(), bytes);
    assert_eq!(rig.state().prompt().0, "SYSTEM\nPRESENCE\nNOTE 1\nlater\n");
}
#[test]
fn rollover_waits_for_exact_durable_memory_terminal() {
    let mut rig = Rig::new(true);
    for n in 1..=4 {
        rig.event(n, "event\n");
        let g = rig.begin(n);
        rig.note(n, g);
    }
    assert_eq!(rig.state().notes().len(), 3);
    let action = rig.effects.last().unwrap().clone();
    assert_eq!(action.capability, "memory.write");
    let args = coglet_fast_loop::cbor_to_json(&coglet_types::Value::Map(
        action
            .args
            .iter()
            .map(|(k, v)| (coglet_types::Value::Text(k.clone()), v.clone()))
            .collect(),
    ))
    .unwrap();
    assert_eq!(args["command"]["record"]["text"], "NOTE 1\n");
    assert_eq!(
        args["command"]["record"]["provenance"]["scope"],
        "attention.note"
    );
    rig.ack(5, &action, USER, true);
    assert_eq!(rig.state().notes()[0].generation, 1);
    rig.ack(6, &action, MEMORY, true);
    assert_eq!(
        rig.state()
            .notes()
            .iter()
            .map(|n| n.generation)
            .collect::<Vec<_>>(),
        vec![2, 3, 4]
    );
    let state = rig.state().encode();
    rig.ack(6, &action, MEMORY, true);
    assert_eq!(rig.state().encode(), state);
}
#[test]
fn absent_or_refused_memory_is_bounded_and_reflexes_still_dispatch() {
    for memory in [false, true] {
        let mut rig = Rig::new(memory);
        rig.refuse = true;
        for n in 1..=4 {
            rig.event(n, "raw\n");
            let g = rig.begin(n);
            rig.note(n, g);
        }
        assert!(rig.state().eviction().is_some());
        for n in 5..=500 {
            rig.event(n, "raw\n");
            assert_eq!(rig.command(n, Input::Begin), Output::Refused);
            assert!(rig.files[STATE].len() < 10_000);
        }
        // Attention backpressure cannot stop the existing deterministic stop path.
        rig.input(501, USER, "user.request", json!({"intent":"stop"}), None);
        assert!(rig.effects.iter().any(|a| a.capability == "body.stop"));
        assert_eq!(rig.state().notes().len(), 3);
    }
}
#[test]
fn exact_limits_logical_ttl_and_incomplete_ranges() {
    let c = config(false);
    let mut a = Attention::new(c.limits, c.system, c.presence).unwrap();
    assert_eq!(
        a.apply(
            1,
            Input::Event {
                fragment: Fragment {
                    text: "é".repeat(256),
                    tokens: 512
                },
                completed: true
            }
        )
        .unwrap(),
        Output::Event { seq: 1 }
    );
    assert_eq!(
        a.apply(
            2,
            Input::Event {
                fragment: Fragment {
                    text: "x".into(),
                    tokens: 513
                },
                completed: true
            }
        )
        .unwrap(),
        Output::Refused
    );
    a.apply(24_000_001, Input::Prompt).unwrap();
    assert_eq!(a.recent_sequences(), vec![1]);
    a.apply(24_000_002, Input::Prompt).unwrap();
    assert!(a.recent_sequences().is_empty());
    a.apply(
        24_000_002,
        Input::Event {
            fragment: f("incomplete"),
            completed: false,
        },
    )
    .unwrap();
    assert_eq!(a.apply(24_000_002, Input::Begin).unwrap(), Output::Refused);
    let before = a.encode();
    assert!(a.apply(1, Input::Prompt).is_err());
    assert_eq!(a.encode(), before);
}
#[test]
fn two_hour_recorded_session_replays_exact_prompts_and_digests() {
    let mut live = Rig::new(true);

    let mut expected = Vec::new();
    // One Hz scripted voice/event dispatch; logical time only. Summarizer replies
    // are delayed across 3 additional events; no model/network is involved.
    for second in 0..7200u64 {
        let now = second * 1_000_000;
        let input = Input::Event {
            fragment: f("voice event\n"),
            completed: true,
        };
        live.command(now, input.clone());
        if second % 12 == 0 {
            let g = live.begin(now);
            for d in 1..=3 {
                let input = Input::Event {
                    fragment: f("during note\n"),
                    completed: true,
                };
                live.command(now + d, input.clone());
            }
            let input = Input::Note {
                generation: g,
                fragment: f("I kept the goal.\n"),
            };
            live.command(now + 4, input.clone());
            // The replay below also records the exact terminal, not a synthesized
            // replay-time service answer.
            if let Some(action) = live.effects.last().cloned() {
                live.ack(now + 5, &action, MEMORY, true);
            }
        }
        let prompt = live.command(now + 6, Input::Prompt);
        if let Output::Prompt { text, tokens } = &prompt {
            assert!(text.starts_with("SYSTEM\nPRESENCE\n"));
            assert!(text.len() <= 16 + 3 * 64 + 512);
            assert!(*tokens <= 16 + 3 * 64 + 512);
        } else {
            panic!("{prompt:?}");
        }
        expected.push((prompt, live.state().digest().unwrap()));
        assert!(live.files[STATE].len() < 10_000);
    }
    let mut replay = Rig::new(true);
    let mut observed = Vec::new();
    // Freeze the actual guest-channel inputs, including exact IDs/terminals.
    let frozen = serde_json::to_vec(&live.trace).unwrap();
    let trace: Vec<(u64, String, String, Value, String)> = serde_json::from_slice(&frozen).unwrap();
    for (now, source, kind, payload, correlation) in trace {
        let is_prompt = kind == "attention.command" && payload["op"] == "prompt";
        let out = replay.input(now, &source, &kind, payload, Some(correlation));
        if is_prompt {
            observed.push((
                out.last().unwrap().clone(),
                replay.state().digest().unwrap(),
            ));
        }
    }
    assert_eq!(observed, expected);
    assert_eq!(replay.files[STATE], live.files[STATE]);
}

#[test]
fn local_voice_dispatch_while_note_is_in_flight() {
    let mut rig = Rig::new(false);
    rig.event(0, "speech ended\n");
    let generation = rig.begin(0);
    let mut samples = Vec::new();
    for tick in 1..=1000 {
        let start = std::time::Instant::now();
        rig.event(tick * 20_000, "voice partial\n");
        samples.push(start.elapsed().as_micros());
        // A slow note is outstanding; event/reflex processing does not await it.
        assert_eq!(rig.command(tick * 20_000, Input::Begin), Output::Refused);
    }
    samples.sort_unstable();
    println!(
        "LOCAL guest inbox dispatch only: n={} p50={}us p99={}us max={}us; no provider/model/real-voice latency claim",
        samples.len(),
        samples[499],
        samples[989],
        samples[999]
    );
    assert!(
        samples[989] < 200_000,
        "local dispatch exceeded 200ms fixture budget"
    );
    assert_eq!(
        rig.note(20_000_001, generation),
        Output::Noted { generation }
    );
}

const ROUTER_SYSTEM: &str = "Reply with one JSON object holding face_reply.\n";
impl Rig {
    fn routed() -> Self {
        let mut rig = Self::new(true);
        let mut config = config(true);
        config.system = f(ROUTER_SYSTEM);
        config.router = true;
        rig.files
            .insert(CONFIG.into(), serde_json::to_vec(&config).unwrap());
        rig
    }
    /// A novel utterance, with fields the default concierge prompt would carry.
    fn ask(&mut self, now: u64) {
        self.input(
            now,
            USER,
            "user.request",
            json!({"intent":"OUTSIDE intent","mood":"OUTSIDE mood","owner_state":"OUTSIDE owner",
                "user_state":"OUTSIDE user","factory_summary":"OUTSIDE summary"}),
            None,
        );
    }
    /// Checks the newest request against the four sources and returns its bytes.
    fn checked_request(&self, now: u64) -> usize {
        let request = self.requests.last().unwrap();
        assert_eq!(request.capability, "llm.complete");
        assert_eq!(request.input.keys().collect::<Vec<_>>(), ["system", "user"]);
        let system = request.input["system"].as_text().unwrap();
        let user = request.input["user"].as_text().unwrap();
        assert_eq!(system, ROUTER_SYSTEM);
        let mut state = self.state();
        state.apply(now, Input::Prompt).unwrap();
        assert_eq!(format!("{system}{user}"), state.prompt().0);
        assert!(!user.contains("OUTSIDE"), "{user}");
        system.len() + user.len()
    }
}

#[test]
fn router_requests_stay_bounded_and_replay_exactly_over_two_hours() {
    let bound = ROUTER_SYSTEM.len() + "PRESENCE\n".len() + 3 * 64 + 512;
    let mut live = Rig::routed();
    let mut largest = 0;
    for second in 0..7200u64 {
        let now = second * 1_000_000;
        live.event(now, &format!("heard {second}\n"));
        if second % 60 == 0 {
            let generation = live.begin(now);
            live.note(now, generation);
            if let Some(action) = live.effects.last().cloned() {
                live.ack(now, &action, MEMORY, true);
            }
        }
        if second % 12 == 11 {
            let before = live.requests.len();
            live.ask(now);
            assert_eq!(live.requests.len(), before + 1);
            largest = largest.max(live.checked_request(now));
        }
    }
    assert_eq!(live.requests.len(), 600);
    assert!(largest <= bound, "{largest} > {bound}");

    let mut replay = Rig::routed();
    for (now, source, kind, payload, correlation) in live.trace.clone() {
        replay.input(now, &source, &kind, payload, Some(correlation));
    }
    assert_eq!(
        format!("{:?}", replay.requests),
        format!("{:?}", live.requests)
    );
}

#[test]
fn router_prompt_drops_events_older_than_the_recent_window() {
    let mut rig = Rig::routed();
    rig.event(0, "stale\n");
    rig.ask(30_000_000);
    rig.checked_request(30_000_000);
    assert_eq!(rig.requests[0].input["user"].as_text(), Some("PRESENCE\n"));
}

#[test]
fn router_hedge_repeats_the_request_and_cannot_load_other_context() {
    let mut rig = Rig::routed();
    rig.event(1, "first\n");
    rig.ask(2);
    let first = rig.requests[0].clone();
    rig.event(3, "newer\n");
    let timer: Event = serde_json::from_value(json!({"kind":"runtime.timer","source":COGLET,
        "seq":100,"logical_time":2_000_000,"correlation_id":first.correlation_id,
        "payload":{"id":first.id}}))
    .unwrap();
    wake(&mut Context::new(&mut rig, 100, 2_000_000, 42), &[timer]).unwrap();
    assert_eq!(rig.requests.len(), 2);
    assert_eq!(rig.requests[1].input, first.input);
    for request in rig.requests.clone() {
        rig.input(
            2_000_001,
            AUTHORITY,
            "llm.reply",
            json!({"request_id":request.id,"status":"succeeded",
                "output":{"text":"{\"load_context\":true}"}}),
            Some(request.correlation_id),
        );
    }
    assert_eq!(rig.requests.len(), 2);
    assert!(rig.effects.iter().any(|a| a.capability == "face.say"));
}

#[test]
fn router_keeps_the_concierge_request_unless_opted_in() {
    let mut rig = Rig::new(false);
    rig.event(1, "heard\n");
    rig.ask(2);
    let input = &rig.requests[0].input;
    assert!(input.contains_key("asked_again"));
    assert!(input["system"].as_text().unwrap().starts_with("You are"));
    assert!(input["user"].as_text().unwrap().contains("OUTSIDE mood"));
}

/// 1,000 scripted utterances (window event plus router step) with a note
/// outstanding. Returns the sorted per-utterance times in microseconds.
fn router_voice_timeline(rig: &mut Rig) -> Vec<u128> {
    rig.event(0, "earlier goal\n");
    let first = rig.begin(0);
    rig.note(0, first);
    rig.event(0, "speech ended\n");
    let generation = rig.begin(0);
    let mut samples = Vec::new();
    for tick in 1..=1000 {
        let now = tick * 20_000;
        let before = rig.requests.len();
        let start = std::time::Instant::now();
        rig.event(now, "voice partial\n");
        rig.ask(now);
        samples.push(start.elapsed().as_micros());
        assert_eq!(rig.requests.len(), before + 1);
        // The note is still being written.
        assert_eq!(rig.command(now, Input::Begin), Output::Refused);
    }
    rig.checked_request(20_000_000);
    samples.sort_unstable();
    assert_eq!(
        rig.note(20_000_001, generation),
        Output::Noted { generation }
    );
    samples
}

#[test]
fn router_voice_timeline_p99_while_note_is_in_flight() {
    let samples = router_voice_timeline(&mut Rig::routed());
    println!(
        "TEST HOST router step only: n={} p50={}us p99={}us max={}us; no Wasm, provider, model or real voice",
        samples.len(),
        samples[499],
        samples[989],
        samples[999]
    );
    assert!(samples[989] < 200_000, "router step exceeded 200ms");
}
