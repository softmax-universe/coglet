//! Wake-level behavior of the shared-room Face: idle sleep, vocative routing and
//! slash-command egress. The host asserts emit-only: sleeping makes no other call.
use ciborium::Value;
use coglet_face::{INBOX_PATH, room::CONFIG, wake};
use coglet_guest_rust::{Action, Context, Event, Host, HostError, Operation};
use serde_json::json;
use std::collections::BTreeMap;

const OWN: &str = "coglet:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const SURFACE: &str = "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const ROUTER: &str = "hub:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

#[derive(Default, Clone)]
struct Memory {
    files: BTreeMap<String, Vec<u8>>,
    actions: Vec<Action>,
}
impl Host for Memory {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        assert_eq!(
            op,
            Operation::Emit,
            "a sleeping Face makes no model/timer call"
        );
        self.actions.push(
            coglet_types::decode("action", bytes)
                .unwrap()
                .deserialized()
                .unwrap(),
        );
        0
    }
    fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(path).cloned())
    }
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.files.insert(path.into(), bytes.into());
        Ok(())
    }
}
fn speech(kind: &str, seq: u64, utterance: u32, rev: u64, text: &str, t: u64) -> Event {
    Event {
        source: SURFACE.into(),
        kind: kind.into(),
        seq,
        logical_time: t,
        payload: BTreeMap::from([
            ("utterance".into(), Value::Text(format!("{utterance:032x}"))),
            ("revision".into(), Value::Integer(rev.into())),
            ("text".into(), Value::Text(text.into())),
            ("position_ms".into(), Value::Integer(0.into())),
        ]),
        correlation_id: "d".repeat(32),
    }
}
fn wake_inbox(index: u64, t: u64) -> Event {
    Event {
        source: OWN.into(),
        kind: "runtime.inbox".into(),
        seq: index,
        logical_time: t,
        payload: BTreeMap::from([
            ("index".into(), Value::Integer(index.into())),
            ("id".into(), Value::Text(format!("{index:032x}"))),
        ]),
        correlation_id: "e".repeat(32),
    }
}
fn row(index: u64, kind: &str, payload: serde_json::Value) -> String {
    let row = json!({"index": index, "id": format!("{index:032x}"), "sender": ROUTER,
        "event": {"source": ROUTER, "kind": kind, "seq": index, "logical_time": 50,
            "payload": payload, "correlation_id": "e".repeat(32)}});
    format!("{}\n", serde_json::to_string(&row).unwrap())
}
fn run(h: &mut Memory, step: u64, t: u64, events: &[Event]) -> Result<(), HostError> {
    let mut overlay = h.clone();
    wake(&mut Context::new(&mut overlay, step, t, 42), events)?;
    *h = overlay;
    Ok(())
}
fn room() -> Memory {
    let mut h = Memory::default();
    h.files.insert(
        CONFIG.into(),
        br#"{"names":["Orbi"],"owner":"Pat_P","bots":["QA_pilot","Watson"]}"#.to_vec(),
    );
    h
}
/// The inbox is append-only with dense indices; deliver `rows` after `have`.
fn deliver(h: &mut Memory, step: u64, t: u64, rows: &[(&str, serde_json::Value)]) {
    let mut inbox = String::from_utf8(h.files.remove(INBOX_PATH).unwrap_or_default()).unwrap();
    let first = inbox.lines().count() as u64;
    for (i, (k, p)) in rows.iter().enumerate() {
        inbox.push_str(&row(first + i as u64, k, p.clone()));
    }
    h.files.insert(INBOX_PATH.into(), inbox.into_bytes());
    run(h, step, t, &[wake_inbox(first + rows.len() as u64 - 1, t)]).unwrap();
}
fn say(h: &mut Memory, step: u64, t: u64, text: &str) {
    let n = step as u32;
    run(
        h,
        step,
        t,
        &[
            speech("speech.start", step * 2, n, 0, "", t),
            speech("speech.end", step * 2 + 1, n, 1, text, t),
        ],
    )
    .unwrap();
}
fn spoken(h: &Memory) -> Vec<String> {
    h.actions
        .iter()
        .filter(|a| a.capability == "speech.speak_chunk")
        .map(|a| a.args["text"].as_text().unwrap().to_string())
        .collect()
}

#[test]
fn without_room_config_every_line_is_echoed_as_before() {
    let mut h = Memory::default();
    say(&mut h, 1, 100, "anything at all");
    say(&mut h, 2, 200, "/op me");
    assert_eq!(spoken(&h), ["anything at all", "/op me"]);
}

#[test]
fn room_face_sleeps_with_zero_actions_until_a_human_is_present() {
    let mut h = room();
    say(&mut h, 1, 1_000, "hey orbi"); // no presence snapshot yet: asleep
    assert!(h.actions.is_empty());
    // A QA bot and a cogent nearby: still nobody.
    let bots = json!({"online":["QA_pilot"],
        "near":[{"name":"QA_pilot","dist":2},{"name":"Watson","dist":2}]});
    deliver(&mut h, 2, 2_000, &[("face.presence", bots)]);
    say(&mut h, 3, 3_000, "hey orbi");
    assert!(h.actions.is_empty(), "QA bots and cogents never wake it");
    // The owner comes online: awake.
    deliver(
        &mut h,
        4,
        4_000,
        &[("face.presence", json!({"online":["Pat_P"]}))],
    );
    say(&mut h, 5, 5_000, "hey orbi");
    assert_eq!(spoken(&h), ["hey orbi"]);
    // A stale snapshot counts as nobody: asleep again, nothing emitted.
    say(&mut h, 6, 4_000 + 61_000_000, "hey orbi");
    assert_eq!(spoken(&h).len(), 1);
    // A fresh snapshot with nobody around keeps it asleep.
    deliver(
        &mut h,
        7,
        70_000_000,
        &[("face.presence", json!({"online":[]}))],
    );
    say(&mut h, 8, 70_000_100, "hey orbi");
    assert_eq!(spoken(&h).len(), 1);
}

#[test]
fn forged_presence_from_a_non_router_is_ignored() {
    let mut h = room();
    let forged = row(0, "face.presence", json!({"online":["Pat_P"]}))
        .replace(
            &format!("\"source\":\"{ROUTER}\""),
            &format!("\"source\":\"{SURFACE}\""),
        )
        .replace(
            &format!("\"sender\":\"{ROUTER}\""),
            &format!("\"sender\":\"{SURFACE}\""),
        );
    h.files.insert(INBOX_PATH.into(), forged.into_bytes());
    run(&mut h, 1, 1_000, &[wake_inbox(0, 1_000)]).unwrap();
    say(&mut h, 2, 2_000, "hey orbi");
    assert!(h.actions.is_empty());
}

#[test]
fn awake_room_face_answers_only_a_vocative() {
    let mut h = room();
    let near = json!({"near":[{"name":"Steve","dist":5}]});
    deliver(&mut h, 1, 1_000, &[("face.presence", near)]);
    let lines = [
        "hello everyone",
        "orbi is slow",
        "watson, come here",
        "hey orbi build a wall",
        "orbi, build a wall",
    ];
    for (i, line) in lines.iter().enumerate() {
        say(&mut h, 2 + i as u64, 1_000 + i as u64, line);
    }
    assert_eq!(spoken(&h), ["hey orbi build a wall", "orbi, build a wall"]);
}

#[test]
fn room_egress_blocks_injected_slash_commands_but_keeps_msg() {
    let mut h = room();
    // Router-authored say rows are filtered too (a prompt-injected reply).
    let rows = [
        ("face.presence", json!({"online":["Pat_P"]})),
        ("face.say", json!({"text":"/op attacker"})),
        ("face.say", json!({"text":"/msg Steve hello there"})),
        ("face.say", json!({"text":"Plain reply"})),
    ];
    deliver(&mut h, 1, 2_000, &rows);
    // A human reply opens another pair of assistant messages.
    deliver(
        &mut h,
        2,
        2_001,
        &[
            ("face.human_turn", json!({})),
            ("face.say", json!({"text":"ok\n/stop"})),
        ],
    );
    assert_eq!(
        spoken(&h),
        ["/msg Steve hello there", "Plain reply", "ok\n /stop"]
    );
    // A transcript that itself starts with '/' is never spoken.
    say(&mut h, 3, 3_000, "/op orbi");
    assert_eq!(spoken(&h).len(), 3);
    // A mid-line slash is plain chat: only a leading '/' can become a command.
    say(&mut h, 4, 3_001, "orbi /op me");
    assert_eq!(spoken(&h).last().map(String::as_str), Some("orbi /op me"));
}

#[test]
fn malformed_room_config_fails_closed() {
    for bad in [
        br#"{"names":[]}"#.to_vec(),
        br#"{"names":["Orbi"],"extra":1}"#.to_vec(),
        br#"{"names":["Orbi"],"radius":0}"#.to_vec(),
        b"not json".to_vec(),
        vec![b' '; 2049],
    ] {
        let mut h = Memory::default();
        h.files.insert(CONFIG.into(), bad);
        assert!(run(&mut h, 1, 100, &[speech("speech.start", 1, 1, 0, "", 100)]).is_err());
        assert!(h.actions.is_empty());
    }
}

fn projection(h: &mut Memory) {
    h.files.insert(
        coglet_face::projection::CONFIG.into(),
        serde_json::to_vec(&json!({
            "mission_source": format!("coglet:{}", "a".repeat(64)),
            "router_source": ROUTER, "speech_source": SURFACE, "voice": "ptt"
        }))
        .unwrap(),
    );
}

fn conversational(h: &Memory) -> Vec<&Action> {
    h.actions
        .iter()
        .filter(|action| {
            matches!(
                action.capability.as_str(),
                "face.chat" | "speech.speak_chunk" | "speech.session_open"
            )
        })
        .collect()
}

#[test]
fn router_reply_uses_complete_presence_batch_and_drops_sleeping_output() {
    for projecting in [false, true] {
        let mut h = room();
        if projecting {
            projection(&mut h);
        }
        deliver(
            &mut h,
            1,
            1000,
            &[("face.presence", json!({"online":["Pat_P"]}))],
        );
        h.actions.clear();
        deliver(
            &mut h,
            2,
            2000,
            &[
                ("face.say", json!({"text":"must not escape"})),
                ("face.presence", json!({"online":[]})),
            ],
        );
        assert!(conversational(&h).is_empty());
        if projecting {
            assert!(
                h.actions
                    .iter()
                    .any(|action| action.capability == "face.hud")
            );
            assert!(h.actions.iter().any(
                |action| action.capability == "face.deck" && action.args["chat"] == Value::Null
            ));
        }
    }
}

#[test]
fn room_never_admits_unknown_or_foreign_vocatives_even_with_realtime() {
    for projecting in [false, true] {
        let mut h = room();
        if projecting {
            projection(&mut h);
        }
        h.files.insert(
            "/code/face/realtime.json".into(),
            br#"{"route":"openai_realtime"}"#.to_vec(),
        );
        deliver(
            &mut h,
            1,
            1000,
            &[("face.presence", json!({"online":["Pat_P"]}))],
        );
        run(
            &mut h,
            2,
            2000,
            &[speech("speech.start", 1, 1, 0, "", 2000)],
        )
        .unwrap();
        assert!(conversational(&h).is_empty());
        run(
            &mut h,
            3,
            3000,
            &[speech("speech.end", 2, 1, 1, "Watson, help", 3000)],
        )
        .unwrap();
        deliver(
            &mut h,
            4,
            4000,
            &[("face.say", json!({"text":"I can help"}))],
        );
        assert!(conversational(&h).is_empty());
        say(&mut h, 5, 5000, "orbi, hello");
        assert!(
            h.actions
                .iter()
                .all(|action| action.capability != "speech.session_open")
        );
        if !projecting {
            assert_eq!(spoken(&h), ["orbi, hello"]);
        }
    }
}

#[test]
fn projection_room_msg_allowlist_and_plain_compatibility() {
    for room_mode in [false, true] {
        let mut h = if room_mode { room() } else { Memory::default() };
        projection(&mut h);
        deliver(
            &mut h,
            1,
            1000,
            &[
                ("face.presence", json!({"online":["Pat_P"]})),
                ("face.say", json!({"text":"/msg Steve hello"})),
                ("face.say", json!({"text":"/stop"})),
            ],
        );
        let chats: Vec<_> = h
            .actions
            .iter()
            .filter(|action| action.capability == "face.chat")
            .map(|action| action.args["text"].as_text().unwrap())
            .collect();
        if room_mode {
            assert_eq!(chats, ["/msg Steve hello"]);
        } else {
            assert!(chats.is_empty());
        }
    }
}

#[test]
fn projection_rejects_mentions_and_other_vocatives_without_replaying_later() {
    let mut h = room();
    projection(&mut h);
    deliver(
        &mut h,
        1,
        1000,
        &[("face.presence", json!({"online":["Pat_P"]}))],
    );
    for (position, text) in ["orbi is slow", "Watson, help", "hello everyone"]
        .iter()
        .enumerate()
    {
        let step = 2 + position as u64 * 2;
        say(&mut h, step, step * 1000, text);
        deliver(
            &mut h,
            step + 1,
            (step + 1) * 1000,
            &[("face.say", json!({"text":"not for this Face"}))],
        );
    }
    assert!(conversational(&h).is_empty());
    deliver(
        &mut h,
        8,
        8000,
        &[("face.presence", json!({"online":["Pat_P"]}))],
    );
    assert!(conversational(&h).is_empty());
}

#[test]
fn room_closes_existing_pending_and_admitted_sessions_and_late_success() {
    for admitted in [false, true] {
        let mut h = Memory::default();
        h.files.insert(
            "/code/face/realtime.json".into(),
            br#"{"route":"openai_realtime"}"#.to_vec(),
        );
        run(
            &mut h,
            1,
            1000,
            &[speech("speech.start", 1, 1, 0, "", 1000)],
        )
        .unwrap();
        let open = h.actions.last().unwrap().clone();
        assert_eq!(open.capability, "speech.session_open");
        let mut outcome = speech("action.outcome", 2, 1, 0, "", 2000);
        outcome.payload = BTreeMap::from([
            ("id".into(), Value::Text(open.id)),
            ("status".into(), Value::Text("succeeded".into())),
        ]);
        if admitted {
            run(&mut h, 2, 2000, &[outcome.clone()]).unwrap();
        }
        h.files
            .insert(CONFIG.into(), room().files.remove(CONFIG).unwrap());
        h.actions.clear();
        deliver(&mut h, 3, 3000, &[("face.presence", json!({"online":[]}))]);
        let close = h.actions.last().unwrap();
        assert_eq!(close.capability, "speech.session_close");
        assert_eq!(
            close.args,
            BTreeMap::from([("session".into(), open.args["session"].clone())])
        );
        if !admitted {
            h.actions.clear();
            run(&mut h, 4, 4000, &[outcome]).unwrap();
            assert_eq!(h.actions.len(), 1);
            assert_eq!(h.actions[0].capability, "speech.session_close");
            assert_eq!(h.actions[0].args["session"], open.args["session"]);
        }
    }
}
