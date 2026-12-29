use coglet_face::{
    ID, INBOX_PATH, STATE_PATH,
    projection::{CONFIG, SNAPSHOT},
    wake,
};
use coglet_fast_loop_work::mission;
use coglet_guest_rust::{Action, Context, Event, Host, HostError, Operation};
use serde_json::{Value, json};
use std::collections::BTreeMap;
const SLOW: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const ROUTER: &str = "hub:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const FAST: &str = "coglet:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
const PLAN: &str = "coglet:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
const SPEECH: &str = "surface:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
const CORR: &str = "11111111111111111111111111111111";
#[derive(Clone, Default)]
struct Memory {
    files: BTreeMap<String, Vec<u8>>,
    actions: Vec<Action>,
    deny: bool,
}
impl Host for Memory {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        assert_eq!(
            op,
            Operation::Emit,
            "projection never calls a model, timer or body"
        );
        if self.deny {
            return 2;
        }
        self.actions.push(
            coglet_types::decode("action", bytes)
                .unwrap()
                .deserialized()
                .unwrap(),
        );
        0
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
            let at = (offset as usize).min(b.len());
            b[at..at.saturating_add(limit).min(b.len())].to_vec()
        }))
    }
    fn write_file(&mut self, p: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.files.insert(p.into(), bytes.into());
        Ok(())
    }
}
// Only the real Slow producer may schedule its reconciliation timer. Face
// continues to use Memory directly, whose emit-only assertion stays strict.
#[derive(Default)]
struct SlowMemory {
    memory: Memory,
    timers: usize,
}
impl Host for SlowMemory {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        if op == Operation::Timer {
            self.timers += 1;
            0
        } else {
            self.memory.call(op, bytes)
        }
    }
    fn read_file(&mut self, p: &str) -> Result<Option<Vec<u8>>, HostError> {
        self.memory.read_file(p)
    }
    fn read_file_range(
        &mut self,
        p: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        self.memory.read_file_range(p, offset, limit)
    }
    fn write_file(&mut self, p: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.memory.write_file(p, bytes)
    }
}
fn event(source: &str, kind: &str, seq: u64, payload: Value) -> Event {
    serde_json::from_value(json!({"source":source,"kind":kind,"seq":seq,"logical_time":1,"correlation_id":CORR,"payload":payload})).unwrap()
}
fn setup(voice: &str) -> Memory {
    let mut m = Memory::default();
    m.files.insert(CONFIG.into(), serde_json::to_vec(&json!({"mission_source":SLOW,"router_source":ROUTER,"speech_source":SPEECH,"voice":voice})).unwrap());
    m
}
fn run(m: &mut Memory, step: u64, events: &[Event]) -> Result<Vec<Action>, HostError> {
    let mut staged = m.clone();
    let at = staged.actions.len();
    wake(&mut Context::new(&mut staged, step, step, 42), events)?;
    let actions = staged.actions[at..].to_vec();
    *m = staged;
    Ok(actions)
}
fn focus(seq: u64, mission: &str) -> Event {
    event(
        ROUTER,
        "face.focus",
        seq,
        json!({"mission":mission,"intent":"Build a castle","audience":"user","feature_request":"bridge"}),
    )
}
fn report(seq: u64, mission: &str, status: &str, done: u64, total: u64) -> Event {
    event(
        SLOW,
        "intent.report",
        seq,
        json!({"mission":mission,"intent":"mc.place","status":status,
        "progress":{"done":done,"total":total,"unit":"blocks","phase":"placing"},"question":"Which stone should I use?"}),
    )
}
fn feature(seq: u64, request: &str, state: &str, summary: &str) -> Event {
    event(
        ROUTER,
        "feature.update",
        seq,
        json!({"to":ID,"request":request,"state":state,"summary":summary}),
    )
}
fn args(a: &Action) -> Value {
    serde_json::to_value(&a.args).unwrap()
}
fn last<'a>(a: &'a [Action], cap: &str) -> &'a Action {
    a.iter().rev().find(|a| a.capability == cap).unwrap()
}
fn snapshot(m: &Memory) -> Value {
    serde_json::from_slice(&m.files[SNAPSHOT]).unwrap()
}
fn inbox(m: &mut Memory, events: &[Event]) -> Event {
    let rows: String = events
        .iter()
        .enumerate()
        .map(|(i, e)| {
            format!(
                "{}\n",
                json!({"index":i,"id":format!("{i:032x}"),"sender":e.source,"event":e})
            )
        })
        .collect();
    m.files.insert(INBOX_PATH.into(), rows.into_bytes());
    event(
        ID,
        "runtime.inbox",
        1,
        json!({"index":events.len()-1,"id":"0".repeat(32)}),
    )
}

#[test]
fn one_real_receipt_stream_projects_hud_deck_inspectors_and_live_chat() {
    let mut slow = SlowMemory::default();
    slow.memory.files.insert(
        mission::CONFIG.into(),
        serde_json::to_vec(&json!({"coglet":SLOW,"fast":FAST,"planner":PLAN})).unwrap(),
    );
    let request = event(
        PLAN,
        "slow.intent",
        1,
        json!({"request":"req","reconciliation":"replace","mission":"castle","intent":"build","total":10,"unit":"blocks","phase":"placing","evidence":"placed","tasks":[{"id":"one","skill":"place"},{"id":"two","skill":"place"}]}),
    );
    let mut produced = Vec::new();
    for (step,e) in [request,
        event(FAST,"slow.control",2,json!({"kind":"acquired","lease":1,"cursor":{"mission":"castle","verified_step":0,"uncertain":false}})),
        event(FAST,"slow.control",3,json!({"kind":"verified","lease":1,"cursor":{"mission":"castle","verified_step":1,"uncertain":false},"evidence":{"placed":3},"receipt_id":"2".repeat(32)}))].into_iter().enumerate() {
        coglet_fast_loop_work::wake(&mut Context::new(&mut slow, step as u64+1, 1, 42), &[e]).unwrap();
    }
    assert!(slow.timers > 0, "Slow producer schedules reconciliation");
    for (i, a) in slow
        .memory
        .actions
        .iter()
        .filter(|a| a.capability == "intent.report")
        .enumerate()
    {
        produced.push(event(SLOW, "intent.report", i as u64 + 1, args(a)));
    }
    assert!(produced.len() >= 2);
    assert_eq!(
        produced.last().unwrap().payload["progress"],
        report(1, "castle", "working", 3, 10).payload["progress"]
    );
    let mut m = setup("ptt");
    let mut stream = vec![focus(1, "castle")];
    stream.extend(produced);
    stream.push(feature(
        2,
        "bridge",
        "building",
        "I'm learning to build bridges.",
    ));
    let wake = inbox(&mut m, &stream);
    let actions = run(&mut m, 1, std::slice::from_ref(&wake)).unwrap();
    assert_eq!(
        args(last(&actions, "face.hud"))["text"],
        "Build a castle (30% · 3/10)"
    );
    let deck = args(last(&actions, "face.deck"));
    assert_eq!(
        deck["strip"],
        "Fast: ready | Slow: working | Factory: building"
    );
    assert_eq!(deck["inspectors"].as_array().unwrap().len(), 3);
    assert_eq!(deck["inspectors"][1]["progress"]["done"], 3);
    assert_eq!(deck["chat"], "I'm learning to build bridges.");
    assert_eq!(
        args(last(&actions, "face.chat"))["text"],
        args(last(&actions, "speech.speak_chunk"))["text"]
    );
    assert!(
        actions
            .iter()
            .all(|a| a.correlation_id == CORR && a.coglet == ID)
    );
    assert!(
        run(&mut m, 2, &[wake]).unwrap().is_empty(),
        "inbox restart does not replay speech"
    );
    assert_eq!(snapshot(&m)["hud"], "Build a castle (30% · 3/10)");
    let slow_before = slow.memory.files.clone();
    assert!(
        run(
            &mut m,
            3,
            &[event(SPEECH, "speech.barge_in", 1, json!({"mode":"stop"}))]
        )
        .unwrap()
        .is_empty()
    );
    assert_eq!(slow.memory.files, slow_before);
    // The actual producer continues its original lease/cursor after speech stops.
    let next = event(
        FAST,
        "slow.control",
        4,
        json!({"kind":"verified","lease":1,
        "cursor":{"mission":"castle","verified_step":2,"uncertain":false},
        "evidence":{"placed":7},"receipt_id":"3".repeat(32)}),
    );
    coglet_fast_loop_work::wake(&mut Context::new(&mut slow, 4, 1, 42), &[next]).unwrap();
    let a = run(
        &mut m,
        4,
        &[event(
            SLOW,
            "intent.report",
            100,
            args(last(&slow.memory.actions, "intent.report")),
        )],
    )
    .unwrap();
    assert_eq!(
        args(last(&a, "face.hud"))["text"],
        "Build a castle (100% · 10/10)"
    );
}

#[test]
fn housekeeping_and_unfocused_reports_never_hijack_user_surfaces() {
    let mut m = setup("full_duplex");
    run(
        &mut m,
        1,
        &[focus(1, "castle"), report(1, "castle", "working", 3, 10)],
    )
    .unwrap();
    let before = snapshot(&m);
    let mut background = focus(2, "docs");
    background.payload = event(
        ROUTER,
        "face.focus",
        2,
        json!({"mission":"docs","intent":"Document editor actuators","audience":"housekeeping"}),
    )
    .payload;
    assert!(
        run(
            &mut m,
            2,
            &[background, report(2, "docs", "working", 8, 10)]
        )
        .unwrap()
        .is_empty()
    );
    assert_eq!(snapshot(&m), before);
    let a = run(
        &mut m,
        3,
        &[feature(
            3,
            "docs",
            "building",
            "ticket.submit Document actuators",
        )],
    )
    .unwrap();
    assert!(
        a.iter()
            .all(|a| matches!(a.capability.as_str(), "face.hud" | "face.deck"))
    );
    assert_eq!(snapshot(&m)["hud"], before["hud"]);
    assert!(!serde_json::to_string(&a).unwrap().contains("ticket.submit"));
    assert!(!serde_json::to_string(&a).unwrap().contains("Document"));
    let mut new = setup("ptt");
    assert!(
        run(&mut new, 1, &[report(1, "docs", "working", 8, 10)])
            .unwrap()
            .is_empty()
    );
}

#[test]
fn concise_followups_are_shared_by_chat_deck_ptt_and_full_duplex() {
    for voice in ["ptt", "full_duplex"] {
        let mut m = setup(voice);
        let a = run(
            &mut m,
            1,
            &[focus(1, "castle"), report(1, "castle", "needs_help", 3, 10)],
        )
        .unwrap();
        assert_eq!(
            args(last(&a, "face.chat"))["text"],
            "Which stone should I use?"
        );
        assert_eq!(
            args(last(&a, "speech.speak_chunk"))["text"],
            "Which stone should I use?"
        );
        assert_eq!(
            args(last(&a, "face.deck"))["chat"],
            "Which stone should I use?"
        );
        let a = run(&mut m, 2, &[report(2, "castle", "done", 10, 10)]).unwrap();
        assert_eq!(args(last(&a, "face.chat"))["text"], "Done: Build a castle.");
        assert_eq!(
            args(last(&a, "face.hud"))["text"],
            "Build a castle (100% · 10/10)"
        );
    }
}

#[test]
fn barge_in_and_next_turn_touch_no_mission_or_job_and_do_not_queue_speech() {
    for voice in ["ptt", "full_duplex"] {
        for mode in ["stop", "duck"] {
            let mut m = setup(voice);
            run(
                &mut m,
                1,
                &[focus(1, "castle"), report(1, "castle", "working", 3, 10)],
            )
            .unwrap();
            let before: Value = serde_json::from_slice(&m.files[STATE_PATH]).unwrap();
            let a = run(
                &mut m,
                2,
                &[event(
                    SPEECH,
                    "speech.barge_in",
                    1,
                    json!({"mode":mode,"stream":"a".repeat(32)}),
                )],
            )
            .unwrap();
            assert!(
                a.is_empty(),
                "native reflex owns speech stop; guest must not cancel work"
            );
            let after: Value = serde_json::from_slice(&m.files[STATE_PATH]).unwrap();
            for key in ["focus", "report", "feature", "mission_seq"] {
                assert_eq!(before["projection"][key], after["projection"][key]);
            }
            let a = run(
                &mut m,
                3,
                &[
                    event(
                        SPEECH,
                        "speech.start",
                        2,
                        json!({"utterance":"b".repeat(32)}),
                    ),
                    report(2, "castle", "needs_help", 3, 10),
                ],
            )
            .unwrap();
            assert!(!a.iter().any(|a| a.capability == "speech.speak_chunk"));
            assert_eq!(
                args(last(&a, "face.chat"))["text"],
                "Which stone should I use?"
            );
            let a = run(&mut m, 4, &[report(3, "castle", "working", 4, 10)]).unwrap();
            assert_eq!(
                args(last(&a, "face.hud"))["text"],
                "Build a castle (40% · 4/10)"
            );
            assert!(m.actions.iter().all(|a| matches!(
                a.capability.as_str(),
                "face.hud" | "face.chat" | "face.deck" | "speech.speak_chunk"
            )));
            assert!(run(&mut m, 5, &[]).unwrap().is_empty());
        }
    }
}

#[test]
fn same_batch_barge_suppresses_speech_regardless_of_report_order() {
    for reversed in [false, true] {
        let mut m = setup("ptt");
        run(&mut m, 1, &[focus(1, "castle")]).unwrap();
        let mut es = vec![
            report(1, "castle", "needs_help", 3, 10),
            event(SPEECH, "speech.barge_in", 1, json!({})),
        ];
        if reversed {
            es.reverse();
        }
        let a = run(&mut m, 2, &es).unwrap();
        assert!(a.iter().all(|a| a.capability != "speech.speak_chunk"));
        assert_eq!(
            args(last(&a, "face.chat"))["text"],
            "Which stone should I use?"
        );
    }
}

#[test]
fn duplicates_late_old_missions_and_unpinned_sources_cannot_rewind() {
    let mut m = setup("off");
    run(
        &mut m,
        1,
        &[focus(1, "old"), report(1, "old", "working", 3, 10)],
    )
    .unwrap();
    let a = run(&mut m, 2, &[focus(2, "new")]).unwrap();
    assert_eq!(args(last(&a, "face.hud"))["text"], "");
    let mut forged = report(100, "new", "done", 10, 10);
    forged.source = FAST.into();
    assert!(
        run(&mut m, 3, &[report(2, "old", "done", 10, 10), forged])
            .unwrap()
            .is_empty()
    );
    let a = run(&mut m, 4, &[report(3, "new", "working", 1, 10)]).unwrap();
    assert!(!a.iter().any(|a| a.capability == "speech.speak_chunk"));
    let before = snapshot(&m);
    assert!(
        run(
            &mut m,
            5,
            &[
                report(3, "new", "done", 10, 10),
                report(1, "new", "working", 0, 10)
            ]
        )
        .unwrap()
        .is_empty()
    );
    assert_eq!(snapshot(&m), before);
}

#[test]
fn unsafe_prose_is_replaced_not_leaked_and_hud_stays_single_line() {
    let mut m = setup("ptt");
    let mut f = focus(1, "castle");
    f.payload.insert(
        "intent".into(),
        ciborium::Value::Text("Build\na\tcastle".into()),
    );
    let mut r = report(1, "castle", "needs_help", 3, 10);
    r.payload.insert(
        "question".into(),
        ciborium::Value::Text("Try mc.place or out_of_reach?".into()),
    );
    let a = run(
        &mut m,
        1,
        &[
            f,
            r,
            feature(2, "bridge", "shipped", "ticket.submit finished"),
        ],
    )
    .unwrap();
    assert_eq!(
        args(last(&a, "face.hud"))["text"],
        "Build a castle (30% · 3/10)"
    );
    assert_eq!(
        args(last(&a, "face.chat"))["text"],
        "The new ability is ready."
    );
    let public = serde_json::to_string(&a).unwrap();
    for token in ["mc.place", "out_of_reach", "ticket.submit"] {
        assert!(!public.contains(token));
    }
    assert!(
        a.iter().any(|a| a.capability == "face.chat"
            && args(a)["text"] == "What would you like me to do next?")
    );
}

#[test]
fn invalid_foreign_and_overflow_progress_cannot_fabricate_completion() {
    let mut m = setup("off");
    run(&mut m, 1, &[focus(1, "castle")]).unwrap();
    assert!(
        run(&mut m, 2, &[report(1, "castle", "working", 11, 10)])
            .unwrap()
            .is_empty()
    );
    let a = run(&mut m, 3, &[report(2, "castle", "working", 0, 0)]).unwrap();
    assert_eq!(
        args(last(&a, "face.hud"))["text"],
        "Build a castle (— · 0/0)"
    );
    let a = run(
        &mut m,
        4,
        &[report(3, "castle", "working", u64::MAX / 2, u64::MAX)],
    )
    .unwrap();
    assert!(
        args(last(&a, "face.hud"))["text"]
            .as_str()
            .unwrap()
            .contains("49%")
    );
    let mut f = feature(2, "bridge", "shipped", "Ready.");
    f.payload
        .insert("to".into(), ciborium::Value::Text(SLOW.into()));
    assert!(run(&mut m, 5, &[f]).unwrap().is_empty());
}

#[test]
fn denied_emit_rolls_back_snapshot_state_and_ids_for_deterministic_retry() {
    let mut m = setup("ptt");
    let initial = m.clone();
    m.deny = true;
    assert!(
        run(
            &mut m,
            1,
            &[focus(1, "castle"), report(1, "castle", "working", 3, 10)]
        )
        .is_err()
    );
    assert!(!m.files.contains_key(STATE_PATH));
    assert!(!m.files.contains_key(SNAPSHOT));
    m.deny = false;
    let a = run(
        &mut m,
        1,
        &[focus(1, "castle"), report(1, "castle", "working", 3, 10)],
    )
    .unwrap();
    let mut replay = initial;
    let b = run(
        &mut replay,
        1,
        &[focus(1, "castle"), report(1, "castle", "working", 3, 10)],
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(a).unwrap(),
        serde_json::to_value(b).unwrap()
    );
    assert_eq!(m.files, replay.files);
}

#[test]
fn projection_profile_keeps_baseline_and_frozen_work_contract_separate() {
    let manifest: Value =
        serde_json::from_str(include_str!("../projection-manifest.json")).unwrap();
    coglet_types::encode_typed("abi::manifest", &manifest).unwrap();
    assert!(
        !manifest["subscriptions"]
            .as_array()
            .unwrap()
            .contains(&json!("intent.report"))
    );
    let mut m = setup("ptt");
    let frozen = event(
        SLOW,
        "intent.report",
        1,
        json!({"request":"a".repeat(32),"owner":ID,"executor":SLOW,"turn":"b".repeat(32),"call":"c".repeat(32),"epoch":1,"deadline":100,"status":"succeeded","summary":"fabricated"}),
    );
    assert!(run(&mut m, 1, &[frozen]).unwrap().is_empty());
    let say = event(
        ROUTER,
        "face.say",
        2,
        json!({"text":"mc.place housekeeping"}),
    );
    let w = inbox(&mut m, &[say]);
    assert!(
        run(&mut m, 2, &[w]).unwrap().is_empty(),
        "legacy say cannot bypass the projector"
    );
}

#[test]
fn speech_is_coalesced_and_outcome_fenced_at_the_real_adapter_boundary() {
    let mut m = setup("ptt");
    let a = run(
        &mut m,
        1,
        &[
            focus(1, "castle"),
            // One chat message here leaves room for the queued feature reply
            // under Words' two-message bound.
            report(2, "castle", "needs_help", 3, 10),
        ],
    )
    .unwrap();
    assert_eq!(
        a.iter()
            .filter(|a| a.capability == "speech.speak_chunk")
            .count(),
        1
    );
    let first = last(&a, "speech.speak_chunk");
    assert_eq!(args(first)["text"], "Which stone should I use?");
    let mut adapter = coglet_surface_rust::speech::SpeechState::default();
    adapter
        .check(&first.capability, &first.coglet, &args(first), None, &[])
        .unwrap();
    adapter.admit(&first.capability, &first.coglet, &first.id, &args(first), 1);
    let a = run(
        &mut m,
        2,
        &[feature(2, "bridge", "shipped", "Bridges are ready.")],
    )
    .unwrap();
    assert!(a.iter().all(|a| a.capability != "speech.speak_chunk"));
    let mut wrong = event(
        FAST,
        "action.outcome",
        1,
        json!({"id":first.id,"status":"succeeded"}),
    );
    assert!(run(&mut m, 3, &[wrong.clone()]).unwrap().is_empty());
    adapter.terminal(&first.capability, &args(first), &first.id, true);
    wrong.source = SPEECH.into();
    let rejection = event(
        ID,
        "runtime.action_rejected",
        1,
        json!({"id":first.id,"accepted":false,
        "correlation_id":CORR,"error":{"code":"unavailable","message":"dispatch failed","retryable":false}}),
    );
    for terminal in [wrong, rejection] {
        let mut branch = m.clone();
        let w = inbox(&mut branch, &[terminal]);
        let a = run(&mut branch, 4, &[w]).unwrap();
        let next = last(&a, "speech.speak_chunk");
        assert_eq!(args(next)["text"], "Bridges are ready.");
        adapter
            .check(&next.capability, &next.coglet, &args(next), None, &[])
            .unwrap();
        assert_ne!(args(first)["stream"], args(next)["stream"]);
    }
}

#[test]
fn interruption_survives_restart_until_matching_final_and_discards_waiting_reply() {
    let mut m = setup("full_duplex");
    let a = run(
        &mut m,
        1,
        &[focus(1, "castle"), report(1, "castle", "working", 3, 10)],
    )
    .unwrap();
    let first = last(&a, "speech.speak_chunk");
    run(
        &mut m,
        2,
        &[feature(2, "bridge", "building", "Learning bridges.")],
    )
    .unwrap();
    run(
        &mut m,
        3,
        &[
            event(
                SPEECH,
                "speech.start",
                1,
                json!({"utterance":"a".repeat(32)}),
            ),
            event(SPEECH, "speech.barge_in", 2, json!({"reflex":"stopped"})),
        ],
    )
    .unwrap();
    let a = run(
        &mut m,
        4,
        &[
            event(
                SPEECH,
                "action.outcome",
                3,
                json!({"id":first.id,"status":"cancelled"}),
            ),
            report(2, "castle", "needs_help", 4, 10),
        ],
    )
    .unwrap();
    assert!(a.iter().all(|a| a.capability != "speech.speak_chunk"));
    assert_eq!(
        args(last(&a, "face.hud"))["text"],
        "Build a castle (40% · 4/10)"
    );
    run(
        &mut m,
        5,
        &[event(
            SPEECH,
            "speech.end",
            4,
            json!({"utterance":"b".repeat(32),"revision":1,"text":"wrong"}),
        )],
    )
    .unwrap();
    assert!(
        run(&mut m, 6, &[report(3, "castle", "done", 10, 10)])
            .unwrap()
            .iter()
            .all(|a| a.capability != "speech.speak_chunk")
    );
    assert!(
        run(
            &mut m,
            7,
            &[event(
                SPEECH,
                "speech.end",
                5,
                json!({"utterance":"a".repeat(32),"revision":1,"text":"thanks"})
            )]
        )
        .unwrap()
        .is_empty()
    );
    assert!(
        run(&mut m, 8, &[]).unwrap().is_empty(),
        "no automatic replay of discarded speech"
    );
    let a = run(
        &mut m,
        9,
        &[feature(3, "bridge", "shipped", "Bridges are ready.")],
    )
    .unwrap();
    assert_eq!(
        args(last(&a, "speech.speak_chunk"))["text"],
        "Bridges are ready."
    );
}

#[test]
fn partial_revision_fences_stale_finals_across_wakes() {
    let mut m = setup("ptt");
    run(
        &mut m,
        1,
        &[
            focus(1, "castle"),
            event(
                SPEECH,
                "speech.start",
                1,
                json!({"utterance":"a".repeat(32)}),
            ),
        ],
    )
    .unwrap();
    run(
        &mut m,
        2,
        &[event(
            SPEECH,
            "speech.partial",
            2,
            json!({"utterance":"a".repeat(32),"revision":3,"text":"still talking"}),
        )],
    )
    .unwrap();
    run(
        &mut m,
        3,
        &[event(
            SPEECH,
            "speech.end",
            3,
            json!({"utterance":"a".repeat(32),"revision":2,"text":"stale"}),
        )],
    )
    .unwrap();
    let a = run(&mut m, 4, &[report(1, "castle", "needs_help", 3, 10)]).unwrap();
    assert!(a.iter().all(|a| a.capability != "speech.speak_chunk"));
    run(
        &mut m,
        5,
        &[event(
            SPEECH,
            "speech.end",
            4,
            json!({"utterance":"a".repeat(32),"revision":4,"text":"done"}),
        )],
    )
    .unwrap();
    let a = run(
        &mut m,
        6,
        &[feature(2, "bridge", "shipped", "Bridges are ready.")],
    )
    .unwrap();
    assert_eq!(
        args(last(&a, "speech.speak_chunk"))["text"],
        "Bridges are ready."
    );
}

#[test]
fn configuration_is_opt_in_pinned_and_bounded() {
    let mut baseline = Memory::default();
    assert!(
        run(
            &mut baseline,
            1,
            &[focus(1, "castle"), report(1, "castle", "done", 10, 10)]
        )
        .unwrap()
        .is_empty()
    );
    let mut m = setup("ptt");
    run(&mut m, 1, &[focus(1, "castle")]).unwrap();
    let mut changed: Value = serde_json::from_slice(&m.files[CONFIG]).unwrap();
    changed["mission_source"] = json!(FAST);
    m.files
        .insert(CONFIG.into(), serde_json::to_vec(&changed).unwrap());
    assert!(matches!(run(&mut m, 2, &[]), Err(HostError::Conflict)));
    m.files.insert(CONFIG.into(), vec![b'x'; 2049]);
    assert!(matches!(
        run(&mut m, 2, &[]),
        Err(HostError::ResourceExhausted)
    ));
    m.files.remove(CONFIG);
    assert!(matches!(run(&mut m, 2, &[]), Err(HostError::Conflict)));
    let mut m = setup("ptt");
    m.files.insert(
        CONFIG.into(),
        serde_json::to_vec(&json!([SLOW, ROUTER, SPEECH, "ptt"])).unwrap(),
    );
    assert!(matches!(
        run(&mut m, 1, &[]),
        Err(HostError::InvalidArgument)
    ));
}

#[test]
fn acknowledged_slow_preamble_updates_progress_without_duplicate_chat_or_speech() {
    let mut m = setup("ptt");
    let mut tagged = focus(1, "castle");
    tagged.payload.insert(
        "intent".into(),
        ciborium::Value::Text("[concierge_acked] Build a castle [concierge]".into()),
    );
    let mut prep = report(1, "castle", "working", 0, 10);
    prep.payload
        .insert("concierge_acked".into(), ciborium::Value::Bool(true));
    let first = inbox(&mut m, &[tagged, prep]);
    let actions = run(&mut m, 1, &[first]).unwrap();
    assert_eq!(
        args(last(&actions, "face.hud"))["text"],
        "Build a castle (0% · 0/10)"
    );
    assert!(
        actions
            .iter()
            .all(|a| !matches!(a.capability.as_str(), "face.chat" | "speech.speak_chunk"))
    );
}

#[test]
fn batched_human_turn_resets_only_after_earlier_capped_messages() {
    let mut m = setup("off");
    let say = |seq| {
        event(
            ROUTER,
            "face.say",
            seq,
            json!({"text":format!("update {seq}"),"keep":null}),
        )
    };
    let mut rows = vec![say(1), say(2)];
    let w = inbox(&mut m, &rows);
    let initial = run(&mut m, 1, &[w]).unwrap();
    assert_eq!(
        initial
            .iter()
            .filter(|a| a.capability == "face.chat")
            .count(),
        2
    );
    rows.extend([
        say(3),
        say(4),
        event(ROUTER, "face.human_turn", 5, json!({})),
        say(6),
        say(7),
    ]);
    let w = inbox(&mut m, &rows);
    let actions = run(&mut m, 2, &[w]).unwrap();
    let chats: Vec<_> = actions
        .iter()
        .filter(|a| a.capability == "face.chat")
        .map(|a| args(a)["text"].clone())
        .collect();
    assert_eq!(chats, vec![json!("update 6"), json!("update 7")]);
}

#[test]
fn typed_conversation_keeps_replying_after_three_human_turns() {
    let mut m = setup("off");
    let mut events = Vec::new();
    for turn in 0..3u64 {
        events.extend([
            event(ROUTER, "face.human_turn", turn * 2 + 1, json!({})),
            event(
                ROUTER,
                "face.say",
                turn * 2 + 2,
                json!({"text":"Here is the answer."}),
            ),
        ]);
        let w = inbox(&mut m, &events);
        let actions = run(&mut m, turn + 1, &[w]).unwrap();
        assert_eq!(
            args(last(&actions, "face.chat"))["text"],
            "Here is the answer."
        );
    }
}
#[test]
fn concierge_face_reply_uses_the_pinned_router_inbox_and_face_speech_ownership() {
    let mut m = setup("ptt");
    let untrusted = json!({"text":"Untrusted."});
    let mut wrong_role: Value = serde_json::from_slice(&m.files[CONFIG]).unwrap();
    wrong_role["router_source"] = json!(SPEECH);
    m.files
        .insert(CONFIG.into(), serde_json::to_vec(&wrong_role).unwrap());
    let w = inbox(&mut m, &[event(SPEECH, "face.say", 1, untrusted.clone())]);
    assert!(run(&mut m, 1, &[w]).unwrap().is_empty());

    let mut m = setup("ptt");
    let tagged = json!({"text":"[concierge] I'll   use the outline. [concierge_acked]"});
    let say = event(ROUTER, "face.say", 1, tagged);
    assert!(
        run(&mut m, 1, std::slice::from_ref(&say))
            .unwrap()
            .is_empty()
    );
    let foreign = event(&format!("hub:{}", "f".repeat(64)), "face.say", 2, untrusted);
    let w = inbox(&mut m, &[foreign, say]);
    let actions = run(&mut m, 2, &[w]).unwrap();
    for cap in ["face.chat", "speech.speak_chunk"] {
        assert_eq!(args(last(&actions, cap))["text"], "I'll use the outline.");
    }
}

#[test]
fn live_reports_inject_and_not_found_retires_session() {
    let mut m = setup("full_duplex");
    m.files.insert(
        "/code/face/realtime.json".into(),
        br#"{"route":"openai_realtime"}"#.to_vec(),
    );
    let start = |seq, utterance| {
        event(
            SPEECH,
            "speech.start",
            seq,
            json!({"utterance":format!("{utterance:032x}"),"position_ms":0}),
        )
    };
    let actions = run(&mut m, 1, &[start(1, 1)]).unwrap();
    let open = last(&actions, "speech.session_open");
    let session = args(open)["session"].clone();
    run(
        &mut m,
        2,
        &[
            event(
                SPEECH,
                "action.outcome",
                2,
                json!({"id":open.id,"status":"succeeded"}),
            ),
            focus(1, "castle"),
        ],
    )
    .unwrap();
    let actions = run(
        &mut m,
        3,
        &[
            report(1, "castle", "working", 1, 10),
            feature(2, "bridge", "shipped", "Ready"),
        ],
    )
    .unwrap();
    let injection = last(&actions, "interaction.inject_context");
    assert_eq!(args(injection)["session"], session);
    assert!(actions.iter().all(|a| a.capability != "speech.speak_chunk"));
    run(
        &mut m,
        4,
        &[event(
            SPEECH,
            "action.outcome",
            3,
            json!({"id":injection.id,"status":"failed","error":{"code":"not_found"}}),
        )],
    )
    .unwrap();
    let actions = run(&mut m, 5, &[start(4, 2)]).unwrap();
    assert_ne!(
        args(last(&actions, "speech.session_open"))["session"],
        session
    );
}
