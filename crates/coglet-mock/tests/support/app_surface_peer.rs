use super::*;

use coglet_surface_rust::transport::read_frame;
use std::os::unix::net::UnixListener;

#[test]
fn proof_profiles_are_exact_and_sensitive_resource_is_explicit() {
    for invalid in ["", "ordinary", "Controls"] {
        assert!(Catalog::load().unwrap().configure(invalid, false).is_err());
    }
    for profile in ["views_focus", "controls"] {
        assert!(Catalog::load().unwrap().configure(profile, true).is_err());
    }
    for (profile, count) in [
        ("views_focus", 9),
        ("controls", 11),
        ("settings_safety", 13),
    ] {
        let cat = Catalog::load().unwrap().configure(profile, false).unwrap();
        assert_eq!(cat.granted_operations().len(), count);
        assert_eq!(
            cat.is_foundation("softmax.app.invoke"),
            profile != "views_focus"
        );
        assert_eq!(
            cat.is_foundation("softmax.app.control_changed"),
            profile != "views_focus"
        );
        assert_eq!(
            cat.granted_operations().contains(SENSITIVE),
            profile == "settings_safety"
        );
        let caps = cat.expected_capabilities();
        let mut peer = Peer::new(cat, WINDOW);
        peer.caps(&json!({"clock": HELLO_CLOCK, "entries": caps}))
            .unwrap();
        let mut grant = grant_json();
        grant["operations"] = json!(peer.cat.granted_operations());
        peer.grants(&json!({"epoch": EPOCH, "entries": [grant.clone()]}))
            .unwrap();
        grant["resources"] = json!([RESOURCE, "softmax.app_sensitive_control"]);
        assert!(
            peer.grants(&json!({"epoch": EPOCH, "entries": [grant]}))
                .is_err()
        );
    }
    let cat = Catalog::load()
        .unwrap()
        .configure("settings_safety", true)
        .unwrap();
    let mut grant = grant_json();
    grant["operations"] = json!(cat.granted_operations());
    grant["resources"] = json!([RESOURCE, "softmax.app_sensitive_control"]);
    let mut peer = Peer::new(cat, WINDOW);
    peer.grants(&json!({"epoch": EPOCH, "entries": [grant]}))
        .unwrap();
}

const HELLO_CLOCK: u64 = 1_000_000;
const EPOCH: u64 = 7;
const ID1: &str = "11111111111111111111111111111111";
const ID2: &str = "22222222222222222222222222222222";
const OWNER: &str = "coglet:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const WINDOW: Duration = Duration::from_secs(6);
// Literal expectations (not derived from the catalog code under test).
const EVENTS: [(&str, &str); 3] = [
    ("focus_changed", "app-focus-changed"),
    ("view_changed", "app-view-changed"),
    ("window_changed", "app-window-changed"),
];
const READS: [(&str, &str); 2] = [
    ("controls", "app-controls-result"),
    ("state", "app-state-result"),
];
const ACTIONS: [(&str, &str); 4] = [
    ("close_window", "app-window-args"),
    ("navigate", "app-location"),
    ("open_window", "app-window-args"),
    ("set_focus", "app-focus-args"),
];
fn full(n: &str) -> String {
    format!("softmax.app.{n}")
}
fn names(l: &[(&str, &str)]) -> Vec<String> {
    l.iter().map(|(n, _)| full(n)).collect()
}
fn surface_id() -> String {
    format!("surface:{}", "a".repeat(64))
}
fn s02(m: Json) -> Vec<u8> {
    encode_msg(S02, &m).unwrap()
}
fn hello_frame(clock: u64, versions: Json) -> Vec<u8> {
    let b = json!({"surface": surface_id(), "offer": {"versions": versions}, "clock": clock, "correlation_id": "0123456789abcdef0123456789abcdef"});
    encode_msg(S01, &json!({"type": "hello", "body": b})).unwrap()
}
fn caps_json() -> Json {
    let schemas: serde_json::Map<String, Json> = EVENTS
        .iter()
        .chain(&READS)
        .chain(&ACTIONS)
        .map(|(n, leaf)| {
            (
                full(n),
                json!(format!("https://softmax.com/schemas/app/v1/{leaf}")),
            )
        })
        .collect();
    json!({"name": "softmax.app", "events": names(&EVENTS), "reads": names(&READS), "actions": names(&ACTIONS),
               "exclusive": ["softmax.app_control"], "schemas": schemas})
}
fn caps_frame(entry: Json) -> Vec<u8> {
    caps_frame_at(HELLO_CLOCK, entry)
}
fn caps_frame_at(clock: u64, entry: Json) -> Vec<u8> {
    s02(
        json!({"type": "capabilities", "body": {"revision": 1, "clock": clock, "entries": [entry], "correlation_id": "c".repeat(32)}}),
    )
}
fn grant_json() -> Json {
    let ops: Vec<String> = [&EVENTS[..], &READS[..], &ACTIONS[..]]
        .concat()
        .iter()
        .map(|(n, _)| full(n))
        .collect();
    json!({"coglet": OWNER, "operations": ops, "resources": ["softmax.app_control"], "expires": HELLO_CLOCK + 600_000_000})
}
fn grants_frame(entries: Json) -> Vec<u8> {
    s02(
        json!({"type": "grants", "body": {"epoch": EPOCH, "entries": entries, "correlation_id": "d".repeat(32)}}),
    )
}
fn peer_at(hello_clock: u64) -> Peer {
    let mut p = Peer::new(Catalog::load().unwrap(), WINDOW);
    let out = p
        .on_frame(&hello_frame(hello_clock, json!(["0.2", "0.1"])))
        .unwrap()
        .out;
    assert_eq!(out.len(), 1);
    p.on_frame(&caps_frame_at(hello_clock, caps_json()))
        .unwrap();
    p
}
fn ready_peer() -> Peer {
    let mut p = peer_at(HELLO_CLOCK);
    p.on_frame(&grants_frame(json!([grant_json()]))).unwrap();
    assert!(p.ready());
    p
}
fn act(op: &str, args: Json, id: &str) -> Cmd {
    Cmd::Act {
        op: op.into(),
        args,
        id: id.into(),
    }
}
fn nav() -> Json {
    json!({"window": "settings", "route": "general"})
}
fn decode_s02(raw: &[u8]) -> Json {
    to_json(&coglet_types::decode(S02, raw).unwrap()).unwrap()
}
fn outcome_event(seq: u64, id: &str, status: &str) -> Vec<u8> {
    let p = if status == "succeeded" {
        json!({"id": id, "correlation_id": id, "status": status, "result": {}})
    } else {
        json!({"id": id, "correlation_id": id, "status": status, "error": {"code": "permission_denied", "message": "no", "retryable": false}})
    };
    s02(
        json!({"type": "event", "body": {"source": surface_id(), "kind": "action.outcome", "seq": seq, "logical_time": 1, "payload": p, "correlation_id": id}}),
    )
}
fn accept_frame(id: &str, accepted: bool) -> Vec<u8> {
    let mut b = json!({"id": id, "correlation_id": id, "accepted": accepted});
    if !accepted {
        b["error"] = json!({"code": "permission_denied", "message": "no", "retryable": false});
    }
    s02(json!({"type": "accept", "body": b}))
}
fn view_event(seq: u64, payload: Json) -> Vec<u8> {
    view_event_at(seq, 1, &surface_id(), payload)
}
fn view_event_at(seq: u64, logical: u64, source: &str, payload: Json) -> Vec<u8> {
    s02(
        json!({"type": "event", "body": {"source": source, "kind": "softmax.app.view_changed", "seq": seq, "logical_time": logical, "payload": payload, "correlation_id": "e".repeat(32)}}),
    )
}

#[test]
fn sha256_vector_and_catalog_pin() {
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        sha256_hex(&[b'a'; 1000]),
        "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3"
    );
    assert_eq!(sha256_hex(CATALOG), PIN);
    assert!(Catalog::load().is_ok());
}

#[test]
fn handshake_replies_0_2_with_hello_correlation_and_withholds_commands_until_grants() {
    let mut p = Peer::new(Catalog::load().unwrap(), WINDOW);
    assert!(p.command(act(&full("navigate"), nav(), ID1)).is_err());
    let inc = p
        .on_frame(&hello_frame(HELLO_CLOCK, json!(["0.2", "0.1"])))
        .unwrap();
    let reply = to_json(&coglet_types::decode(S01, &inc.out[0]).unwrap()).unwrap();
    assert_eq!(
        reply,
        json!({"type": "hello_reply", "body": {"selection": {"version": "0.2"}, "correlation_id": "0123456789abcdef0123456789abcdef"}})
    );
    assert!(
        p.command(act(&full("navigate"), nav(), ID1)).is_err(),
        "no commands before caps/grants"
    );
    p.on_frame(&caps_frame(caps_json())).unwrap();
    assert!(p.command(act(&full("navigate"), nav(), ID1)).is_err());
    p.on_frame(&grants_frame(json!([grant_json()]))).unwrap();
    assert!(p.command(act(&full("navigate"), nav(), ID1)).is_ok());
    assert!(
        Peer::new(Catalog::load().unwrap(), WINDOW)
            .on_frame(&hello_frame(1, json!(["0.1"])))
            .is_err(),
        "0.2 must be offered"
    );
    assert!(
        Peer::new(Catalog::load().unwrap(), WINDOW)
            .on_frame(&caps_frame(caps_json()))
            .is_err(),
        "hello first"
    );
}

#[test]
fn caps_and_grants_mismatches_are_refused() {
    let mutations: Vec<Box<dyn Fn(&mut Json)>> = vec![
        Box::new(|c| {
            c["actions"].as_array_mut().unwrap().pop();
        }),
        Box::new(|c| c["actions"].as_array_mut().unwrap().push(json!(SENSITIVE))),
        Box::new(|c| {
            c["actions"]
                .as_array_mut()
                .unwrap()
                .push(json!("softmax.app.invoke"))
        }),
        Box::new(|c| {
            c["actions"]
                .as_array_mut()
                .unwrap()
                .push(json!("softmax.app.set_setting"))
        }),
        Box::new(|c| {
            c["events"]
                .as_array_mut()
                .unwrap()
                .push(json!("softmax.app.control_changed"))
        }),
        Box::new(|c| c["exclusive"] = json!(["softmax.app_control", "audio.mic"])),
        Box::new(|c| c["exclusive"] = json!([])),
        Box::new(|c| {
            c["schemas"]["softmax.app.navigate"] =
                json!("https://softmax.com/schemas/app/v1/app-empty")
        }),
        Box::new(|c| c["name"] = json!("softmax.app_sensitive")),
    ];
    for m in mutations {
        let mut c = caps_json();
        m(&mut c);
        let mut p = Peer::new(Catalog::load().unwrap(), WINDOW);
        p.on_frame(&hello_frame(HELLO_CLOCK, json!(["0.2"])))
            .unwrap();
        assert!(p.on_frame(&caps_frame(c)).is_err());
    }
    let mut p = Peer::new(Catalog::load().unwrap(), WINDOW);
    p.on_frame(&hello_frame(HELLO_CLOCK, json!(["0.2"])))
        .unwrap();
    assert!(p.on_frame(&caps_frame(json!({"name": "x.y", "events": [], "reads": [], "actions": [], "exclusive": [], "schemas": {}}))).is_err());
    let g = grant_json();
    let with = |k: &str, v: Json| {
        let mut x = grant_json();
        x[k] = v;
        json!([x])
    };
    let mut ops = names(&[&EVENTS[..], &READS[..], &ACTIONS[..]].concat());
    let mut dup = ops.clone();
    dup.push(full("navigate"));
    ops.push(SENSITIVE.into());
    let mut with_deferred = names(&[&EVENTS[..], &READS[..], &ACTIONS[..]].concat());
    with_deferred.push(full("invoke"));
    let bad: Vec<Json> = vec![
        with("operations", json!(with_deferred)),
        json!([]),
        json!([g.clone(), g.clone()]),
        with("coglet", json!(format!("coglet:{}", "c".repeat(64)))),
        with("resources", json!(["softmax.app_control", "audio.speaker"])),
        with("resources", json!([])),
        with("expires", json!(HELLO_CLOCK)),
        with("operations", json!(ops)),
        with("operations", json!([full("navigate")])),
        with("operations", json!(dup)),
    ];
    for entries in bad {
        let mut p = peer_at(HELLO_CLOCK);
        assert!(
            p.on_frame(&grants_frame(entries.clone())).is_err(),
            "{entries}"
        );
    }
}

#[test]
fn wrong_epoch_negative_uses_foundation_set_focus_and_requires_refusal() {
    let command =
        || parse_cmd(format!(r#"{{"kind":"wrong_epoch","id":"{ID1}"}}"#).as_bytes()).unwrap();
    let mut p = ready_peer();
    let raw = p.command(command()).unwrap();
    let sent = decode_s02(&raw);
    assert_eq!(sent["body"]["grant_epoch"], json!(EPOCH + 1));
    assert_eq!(
        sent["body"]["action"]["capability"],
        "softmax.app.set_focus"
    );
    assert_eq!(
        sent["body"]["action"]["args"],
        json!({"window":"settings", "control":"settings.shortcuts.open"})
    );
    p.on_frame(&accept_frame(ID1, false)).unwrap();
    assert!(p.unanswered().is_empty());
    assert_eq!(p.command(Cmd::Retry { id: ID1.into() }).unwrap(), raw);
    let mut bad = ready_peer();
    bad.command(command()).unwrap();
    assert!(
        bad.on_frame(&accept_frame(ID1, true)).is_err(),
        "wrong epoch accepted by surface must fail the proof"
    );
    assert!(
        parse_cmd(format!(r#"{{"kind":"wrong_epoch","id":"{ID1}","epoch":999}}"#).as_bytes())
            .is_err()
    );
}

#[test]
fn wrong_schema_negative_is_fixed_granted_operation_and_requires_refusal() {
    let command =
        || parse_cmd(format!(r#"{{"kind":"wrong_schema","id":"{ID1}"}}"#).as_bytes()).unwrap();
    let mut p = ready_peer();
    let sent = decode_s02(&p.command(command()).unwrap());
    assert_eq!(sent["body"]["grant_epoch"], json!(EPOCH));
    assert_eq!(
        sent["body"]["action"]["capability"],
        "softmax.app.set_focus"
    );
    let invalid = json!({"window":"settings", "control":"settings.search", "unexpected":true});
    assert_eq!(sent["body"]["action"]["args"], invalid);
    assert!(
        p.cat
            .check(&p.cat.ops["softmax.app.set_focus"].input, &invalid)
            .is_err()
    );
    p.on_frame(&accept_frame(ID1, false)).unwrap();
    assert!(p.unanswered().is_empty());
    let mut bad = ready_peer();
    bad.command(command()).unwrap();
    assert!(
        bad.on_frame(&accept_frame(ID1, true)).is_err(),
        "schema negative accepted by surface must fail proof"
    );
    for key in ["args", "operation", "epoch"] {
        let mut value = json!({"kind":"wrong_schema", "id":ID1});
        value[key] = json!("caller-controlled");
        assert!(parse_cmd(serde_json::to_string(&value).unwrap().as_bytes()).is_err());
    }
    let mut normal = ready_peer();
    assert!(
        normal
            .command(act("softmax.app.set_focus", invalid, ID1))
            .is_err(),
        "normal act cannot bypass validation"
    );
}

#[test]
fn act_and_read_encoding_use_surface_clock_epoch_and_same_correlation() {
    let mut p = ready_peer();
    let raw = p.command(act(&full("navigate"), nav(), ID1)).unwrap();
    let expected = json!({"type": "act", "body": {"grant_epoch": EPOCH, "action": {"id": ID1, "coglet": OWNER,
            "capability": "softmax.app.navigate", "args": nav(), "deadline": HELLO_CLOCK + 5_000_000, "correlation_id": ID1}}});
    assert_eq!(decode_s02(&raw), expected);
    // Latest surface clock (health) moves the next deadline.
    p.on_frame(&s02(json!({"type": "health", "body": {"state": "ready", "clock": HELLO_CLOCK + 900, "pending": 0, "correlation_id": "f".repeat(32)}}))).unwrap();
    let r = p
        .command(Cmd::Read {
            op: "softmax.app.controls".into(),
            args: json!({"window": "main", "after": null, "limit": 5, "revision": null}),
            id: ID2.into(),
        })
        .unwrap();
    assert_eq!(
        decode_s02(&r),
        json!({"type": "read", "body": {"coglet": OWNER, "capability": "softmax.app.controls",
            "args": {"window": "main", "after": null, "limit": 5, "revision": null}, "grant_epoch": EPOCH,
            "deadline": HELLO_CLOCK + 900 + 5_000_000, "correlation_id": ID2}})
    );
    assert!(p.on_frame(&s02(json!({"type": "health", "body": {"state": "ready", "clock": HELLO_CLOCK, "pending": 0, "correlation_id": "f".repeat(32)}}))).is_err(), "clock must not decrease");
}

#[test]
fn retry_resends_exact_bytes_and_conflicting_ids_are_refused() {
    let mut p = ready_peer();
    let first = p
        .command(act(
            &full("set_focus"),
            json!({"window": "settings", "control": "a"}),
            ID1,
        ))
        .unwrap();
    p.on_frame(&s02(json!({"type": "health", "body": {"state": "ready", "clock": HELLO_CLOCK + 2_000_000, "pending": 0, "correlation_id": "f".repeat(32)}}))).unwrap();
    assert_eq!(
        p.command(Cmd::Retry { id: ID1.into() }).unwrap(),
        first,
        "exact stored bytes, not rebuilt with a new deadline"
    );
    assert_eq!(p.command(Cmd::Retry { id: ID1.into() }).unwrap(), first);
    assert!(
        p.command(act(
            &full("set_focus"),
            json!({"window": "settings", "control": "b"}),
            ID1
        ))
        .is_err(),
        "same id, other bytes"
    );
    assert!(
        p.command(act(
            &full("set_focus"),
            json!({"window": "settings", "control": "a"}),
            ID1
        ))
        .is_err(),
        "same id never replaces"
    );
    assert_eq!(p.command(Cmd::Retry { id: ID1.into() }).unwrap(), first);
    assert!(p.command(Cmd::Retry { id: ID2.into() }).is_err());
    p.command(Cmd::Read {
        op: full("state"),
        args: json!({}),
        id: ID2.into(),
    })
    .unwrap();
    assert!(
        p.command(Cmd::Retry { id: ID2.into() }).is_err(),
        "reads are not retried"
    );
}

#[test]
fn wrong_schema_sibling_float_ungranted_and_direction_are_refused() {
    let mut p = ready_peer();
    let bad = [
        (
            "softmax.app.set_focus",
            json!({"window": "main", "control": "x", "extra": 1}),
        ),
        ("softmax.app.open_window", json!({"window": "nonexistent"})),
        // Deferred operations are in the pinned catalog but refused locally, even with valid args.
        (
            "softmax.app.set_setting",
            json!({"key": "floating_orb", "value": true}),
        ),
        (
            "softmax.app.invoke",
            json!({"window": "settings", "control": "settings.shortcuts.open", "verb": "press"}),
        ),
        ("softmax.app.control_changed", json!({})),
        (
            "softmax.app.navigate",
            json!({"window": "settings", "route": "main"}),
        ),
        ("softmax.app.navigate", json!({"window": "main"})),
        (
            "softmax.app.set_focus",
            json!({"window": "main", "control": 5}),
        ),
        ("softmax.app.state", json!({})),
        ("softmax.app.view_changed", json!({})),
        ("softmax.app.nonexistent", json!({})),
    ];
    for (i, (op, args)) in bad.iter().enumerate() {
        assert!(
            p.command(act(op, args.clone(), &format!("{i:032x}")))
                .is_err(),
            "{op} {args}"
        );
    }
    assert!(
        p.command(Cmd::Read {
            op: full("navigate"),
            args: nav(),
            id: ID2.into()
        })
        .is_err()
    );
    let float = br#"{"kind":"act","operation":"softmax.app.set_focus","args":{"window":"main","control":1.5},"id":"11111111111111111111111111111111"}"#;
    let Cmd::Act { op, args, id } = parse_cmd(float).unwrap() else {
        panic!()
    };
    assert!(
        p.command(Cmd::Act { op, args, id }).is_err(),
        "float refused by the integer profile"
    );
    assert!(p.retained.is_empty(), "refused commands retain nothing");
    // Expired grant (surface clock reaches `expires`) refuses even granted operations.
    let mut q = ready_peer();
    let hc = HELLO_CLOCK + 600_000_000;
    q.on_frame(&s02(json!({"type": "health", "body": {"state": "ready", "clock": hc, "pending": 0, "correlation_id": "f".repeat(32)}}))).unwrap();
    assert!(
        q.command(act(&full("close_window"), json!({"window": "about"}), ID1))
            .is_err()
    );
}

#[test]
fn sensitive_negative_control_is_sent_ungranted_and_never_counted_authorized() {
    let mut p = ready_peer();
    let args = json!({"verb": "press", "window": "settings", "control": "x"});
    let raw = p
        .command(act(&full("invoke_sensitive"), args.clone(), ID1))
        .unwrap();
    assert_eq!(decode_s02(&raw)["body"]["action"]["capability"], SENSITIVE);
    assert!(!p.granted.contains(SENSITIVE));
    p.on_frame(&accept_frame(ID1, false)).unwrap();
    assert!(
        p.on_frame(&outcome_event(1, ID1, "failed")).is_err(),
        "a rejected act gets no outcome"
    );
    let mut q = ready_peer();
    q.command(act(&full("invoke_sensitive"), args.clone(), ID1))
        .unwrap();
    assert!(q.on_frame(&accept_frame(ID1, true)).is_err());
    let mut r = ready_peer();
    r.command(act(&full("invoke_sensitive"), args, ID1))
        .unwrap();
    assert!(r.on_frame(&outcome_event(1, ID1, "succeeded")).is_err());
}

#[test]
fn incoming_events_outcomes_and_replies_are_validated_against_retained_commands() {
    let mut p = ready_peer();
    p.command(act(&full("navigate"), nav(), ID1)).unwrap();
    p.on_frame(&view_event(
        1,
        json!({"revision": 2, "window": "settings", "route": "general"}),
    ))
    .unwrap();
    assert!(
        p.on_frame(&view_event(
            1,
            json!({"revision": 2, "window": "settings", "route": "general"})
        ))
        .is_err(),
        "seq must increase"
    );
    assert!(
        p.on_frame(&view_event(
            2,
            json!({"revision": 2, "window": "settings", "route": "main"})
        ))
        .is_err()
    );
    assert!(
        p.on_frame(&view_event(
            3,
            json!({"revision": 2, "window": "settings", "route": "general", "x": 1})
        ))
        .is_err()
    );
    // Outcome and accept: unknown id, wrong correlation, and over-repeat are refused.
    assert!(p.on_frame(&accept_frame(ID2, true)).is_err());
    p.on_frame(&accept_frame(ID1, true)).unwrap();
    assert!(
        p.on_frame(&accept_frame(ID1, true)).is_err(),
        "no retry sent: a second accept is unexpected"
    );
    p.on_frame(&outcome_event(4, ID1, "succeeded")).unwrap();
    assert!(p.on_frame(&outcome_event(5, ID1, "succeeded")).is_err());
    p.command(Cmd::Retry { id: ID1.into() }).unwrap();
    p.on_frame(&accept_frame(ID1, true)).unwrap();
    p.on_frame(&outcome_event(6, ID1, "succeeded")).unwrap();
    assert!(
        p.on_frame(&outcome_event(7, ID1, "failed")).is_err(),
        "outcome status may not change"
    );
    let wrong = s02(
        json!({"type": "event", "body": {"source": surface_id(), "kind": "action.outcome", "seq": 8, "logical_time": 1,
            "payload": {"id": ID1, "correlation_id": ID1, "status": "succeeded", "result": {"x": 1}}, "correlation_id": ID1}}),
    );
    let mut q = ready_peer();
    q.command(act(&full("navigate"), nav(), ID1)).unwrap();
    q.on_frame(&accept_frame(ID1, true)).unwrap();
    assert!(
        q.on_frame(&wrong).is_err(),
        "result validated against app-empty"
    );
    // read_reply: retained operation selects the output schema.
    let rd = |ok: Json| s02(json!({"type": "read_reply", "body": ok}));
    let mut r = ready_peer();
    r.command(Cmd::Read {
        op: full("controls"),
        args: json!({"window": "main", "after": null, "limit": 1, "revision": null}),
        id: ID2.into(),
    })
    .unwrap();
    assert!(
        r.on_frame(&rd(
            json!({"correlation_id": ID1, "ok": true, "value": {}, "snapshot": 1})
        ))
        .is_err()
    );
    assert!(
        r.on_frame(&rd(
            json!({"correlation_id": ID2, "ok": true, "value": {"windows": []}, "snapshot": 1})
        ))
        .is_err()
    );
    r.on_frame(&rd(json!({"correlation_id": ID2, "ok": true, "value": {"revision": 1, "window": "main", "controls": [], "next": null}, "snapshot": 1}))).unwrap();
    assert!(r.on_frame(&rd(json!({"correlation_id": ID2, "ok": true, "value": {"revision": 1, "window": "main", "controls": [], "next": null}, "snapshot": 1}))).is_err());
    // Surface `error` is surfaced as fatal after being printed.
    let err = s02(
        json!({"type": "error", "body": {"error": {"code": "conflict", "message": "m", "retryable": false}, "correlation_id": "9".repeat(32)}}),
    );
    assert!(ready_peer().on_frame(&err).unwrap().fatal.is_some());
}

#[test]
fn retained_limit_duplicate_ids_and_clock_overflow_are_checked() {
    let mut p = ready_peer();
    for i in 0..MAX_RETAINED {
        p.command(act(&full("navigate"), nav(), &format!("{i:032x}")))
            .unwrap();
    }
    assert!(
        p.command(act(&full("navigate"), nav(), &format!("{:032x}", 9999)))
            .is_err(),
        "257th command refused"
    );
    assert!(
        p.command(act(&full("navigate"), nav(), &format!("{:032x}", 3)))
            .is_err(),
        "duplicate id"
    );
    let mut o = peer_at(u64::MAX - 1);
    let mut g = grant_json();
    g["expires"] = json!(u64::MAX);
    o.on_frame(&grants_frame(json!([g]))).unwrap();
    assert!(
        o.command(act(&full("navigate"), nav(), ID1)).is_err(),
        "deadline addition overflows"
    );
    assert!(o.health(5).is_err(), "health clock overflows");
    assert!(o.health(1).is_ok());
    let mut h = ready_peer();
    let a = decode_s02(&h.health(10).unwrap())["body"]["clock"]
        .as_u64()
        .unwrap();
    let b = decode_s02(&h.health(5).unwrap())["body"]["clock"]
        .as_u64()
        .unwrap();
    assert_eq!(
        (a, b),
        (HELLO_CLOCK + 10, HELLO_CLOCK + 10),
        "health never decreases"
    );
    assert!(
        Peer::new(Catalog::load().unwrap(), WINDOW)
            .health(1)
            .is_err()
    );
}

#[test]
fn retention_boundary_256_unique_reads_retained_257th_refused_retry_identical_no_eviction() {
    assert_eq!(MAX_RETAINED, 256);
    let rid = |i: usize| format!("{:032x}", 0x1000 + i);
    let args = || json!({"window": "main", "after": null, "limit": 1, "revision": null});
    let rd = |id: &str| {
        s02(
            json!({"type": "read_reply", "body": {"correlation_id": id, "ok": true,
            "value": {"revision": 1, "window": "main", "controls": [], "next": null}, "snapshot": 1}}),
        )
    };
    let mut p = ready_peer();
    // One act, completed (accept + outcome), then 255 unique completed reads: exactly 256.
    let first = p.command(act(&full("navigate"), nav(), ID1)).unwrap();
    p.on_frame(&accept_frame(ID1, true)).unwrap();
    p.on_frame(&outcome_event(1, ID1, "succeeded")).unwrap();
    for i in 0..MAX_RETAINED - 1 {
        let id = rid(i);
        p.command(Cmd::Read {
            op: full("controls"),
            args: args(),
            id: id.clone(),
        })
        .unwrap();
        p.on_frame(&rd(&id)).unwrap();
    }
    assert_eq!(
        p.retained.len(),
        MAX_RETAINED,
        "all 256 unique commands retained"
    );
    assert!(p.unanswered().is_empty());
    let before: Vec<String> = p.retained.keys().cloned().collect();
    // The 257th unique read is refused; nothing is inserted or evicted.
    let over = p.command(Cmd::Read {
        op: full("controls"),
        args: args(),
        id: rid(MAX_RETAINED),
    });
    assert!(over.is_err_and(|e| e.contains("retained command limit reached")));
    assert_eq!(
        p.retained.keys().cloned().collect::<Vec<_>>(),
        before,
        "no eviction, no insertion"
    );
    // A completed action retry at capacity is byte-identical, evicts nothing, and requires a replayed outcome.
    let again = p.command(Cmd::Retry { id: ID1.into() }).unwrap();
    assert_eq!(again, first, "retry bytes identical at capacity");
    assert_eq!(p.retained.keys().cloned().collect::<Vec<_>>(), before);
    assert!(
        p.unanswered().contains(&ID1),
        "completed retry must replay terminal bytes"
    );
    p.on_frame(&accept_frame(ID1, true)).unwrap();
    p.on_frame(&outcome_event(2, ID1, "succeeded")).unwrap();
    assert!(p.unanswered().is_empty());
    assert!(
        p.command(Cmd::Read {
            op: full("controls"),
            args: args(),
            id: rid(MAX_RETAINED + 1)
        })
        .is_err()
    );
    assert_eq!(p.retained.len(), MAX_RETAINED);
}

#[test]
fn command_parsing_is_strict_and_bounded() {
    assert_eq!(parse_cmd(br#"{"kind":"close"}"#).unwrap(), Cmd::Close);
    assert_eq!(
        parse_cmd(format!(r#"{{"kind":"retry","id":"{ID1}"}}"#).as_bytes()).unwrap(),
        Cmd::Retry { id: ID1.into() }
    );
    for bad in [
        r#"{"kind":"close","x":1}"#.to_string(),
        r#"{"kind":"retry"}"#.to_string(),
        format!(r#"{{"kind":"act","operation":"navigate","args":{{}},"id":"{ID1}","deadline":1}}"#),
        r#"{"kind":"act","operation":"navigate","args":{},"id":"short"}"#.to_string(),
        format!(r#"{{"kind":"act","operation":"navigate","args":[],"id":"{ID1}"}}"#),
        r#"{"kind":"wat"}"#.into(),
        "[1]".into(),
        "{".into(),
        format!(r#"{{"kind":"retry","id":"{}"}}"#, ID1.replace('1', "A")),
        format!(
            r#"{{"kind":"act","operation":"navigate","args":{{"a":"{}"}},"id":"{ID1}"}}"#,
            "x".repeat(MAX_LINE)
        ),
    ] {
        assert!(
            parse_cmd(bad.as_bytes()).is_err(),
            "{}",
            &bad[..bad.len().min(80)]
        );
    }
    let run_reader = |input: Vec<u8>| {
        let (tx, rx) = sync_channel(8);
        read_commands(io::Cursor::new(input), tx);
        rx.into_iter().collect::<Vec<_>>()
    };
    assert_eq!(
        run_reader(b"{\"kind\":\"close\"}\n".to_vec()),
        vec![Ok(Cmd::Close)]
    );
    assert!(run_reader(b"".to_vec())[0].is_err(), "EOF without close");
    assert!(
        run_reader(b"{\"kind\":\"close\"}".to_vec())[0].is_err(),
        "EOF inside a command"
    );
    assert!(
        run_reader(vec![b'x'; MAX_LINE + 10])[0]
            .as_ref()
            .is_err_and(|e| e.contains("64 KiB"))
    );
}

struct Sink(SyncSender<Vec<u8>>);
impl Write for Sink {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0
            .send(b.to_vec())
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
/// stdout whose consumer never reads: every write blocks forever.
struct Blocked;
impl Write for Blocked {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        loop {
            std::thread::sleep(Duration::from_secs(3600));
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
type Joined = std::thread::JoinHandle<Result<(), String>>;
/// True external socket fixture: the surface side is driven only through the public
/// SDK frame functions over a real Unix socket; `run` owns the peer side.
fn socket_pair_with(
    out: impl Write + Send + 'static,
    pending: Duration,
) -> (
    Joined,
    UnixStream,
    SyncSender<Result<Cmd, String>>,
    tempfile::TempDir,
) {
    let dir = tempfile::tempdir().unwrap();
    let listener = UnixListener::bind(dir.path().join("s")).unwrap();
    let client = UnixStream::connect(dir.path().join("s")).unwrap();
    let (server, _) = listener.accept().unwrap();
    server
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    server
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let (ctx, crx) = sync_channel(8);
    (
        std::thread::spawn(move || run(client, crx, out, pending)),
        server,
        ctx,
        dir,
    )
}
fn socket_pair() -> (
    Joined,
    UnixStream,
    Receiver<Vec<u8>>,
    SyncSender<Result<Cmd, String>>,
    tempfile::TempDir,
) {
    let (otx, orx) = sync_channel::<Vec<u8>>(64);
    let (h, srv, ctx, dir) = socket_pair_with(Sink(otx), WINDOW);
    (h, srv, orx, ctx, dir)
}
fn handshake(srv: &mut UnixStream) {
    write_frame(srv, &hello_frame(HELLO_CLOCK, json!(["0.2"]))).unwrap();
    read_frame(srv).unwrap().unwrap();
    write_frame(srv, &caps_frame(caps_json())).unwrap();
    write_frame(srv, &grants_frame(json!([grant_json()]))).unwrap();
}
fn finished_within(h: &Joined, secs: u64) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end && !h.is_finished() {
        std::thread::sleep(Duration::from_millis(20));
    }
    h.is_finished()
}

#[test]
fn pending_retry_shares_one_terminal_but_completed_retry_requires_replay() {
    let mut peer = ready_peer();
    let raw = peer.command(act(&full("navigate"), nav(), ID1)).unwrap();
    peer.on_frame(&accept_frame(ID1, true)).unwrap();
    assert_eq!(peer.command(Cmd::Retry { id: ID1.into() }).unwrap(), raw);
    peer.on_frame(&accept_frame(ID1, true)).unwrap();
    assert!(!peer.unanswered().is_empty());
    peer.on_frame(&outcome_event(1, ID1, "succeeded")).unwrap();
    assert!(peer.unanswered().is_empty());
    peer.command(Cmd::Retry { id: ID1.into() }).unwrap();
    peer.on_frame(&accept_frame(ID1, true)).unwrap();
    assert!(
        !peer.unanswered().is_empty(),
        "post-completion retry must replay terminal bytes"
    );
    assert!(
        peer.check_pending(Instant::now() + WINDOW + Duration::from_secs(1))
            .is_err()
    );
    peer.on_frame(&outcome_event(2, ID1, "succeeded")).unwrap();
    assert!(peer.unanswered().is_empty());
}

#[test]
fn real_socket_pending_retry_two_accepts_one_outcome_closes_successfully() {
    let (h, mut srv, _orx, ctx, _d) = socket_pair();
    handshake(&mut srv);
    ctx.send(Ok(act(&full("navigate"), nav(), ID1))).unwrap();
    let read_act = |srv: &mut UnixStream| loop {
        let raw = read_frame(srv).unwrap().unwrap();
        if decode_s02(&raw)["type"] == "act" {
            break raw;
        }
    };
    let original = read_act(&mut srv);
    write_frame(&mut srv, &accept_frame(ID1, true)).unwrap();
    ctx.send(Ok(Cmd::Retry { id: ID1.into() })).unwrap();
    assert_eq!(read_act(&mut srv), original);
    write_frame(&mut srv, &accept_frame(ID1, true)).unwrap();
    write_frame(&mut srv, &outcome_event(1, ID1, "succeeded")).unwrap();
    ctx.send(Ok(Cmd::Close)).unwrap();
    await_write_eof(&mut srv);
    srv.shutdown(std::net::Shutdown::Write).unwrap();
    assert!(finished_within(&h, 2));
    assert!(h.join().unwrap().is_ok());
}

#[test]
fn real_socket_handshake_command_retry_health_and_clean_close() {
    let (h, mut srv, orx, ctx, _d) = socket_pair();
    write_frame(&mut srv, &hello_frame(HELLO_CLOCK, json!(["0.2", "0.1"]))).unwrap();
    let reply = read_frame(&mut srv).unwrap().unwrap();
    assert_eq!(
        to_json(&coglet_types::decode(S01, &reply).unwrap()).unwrap()["body"]["selection"],
        json!({"version": "0.2"})
    );
    write_frame(&mut srv, &caps_frame(caps_json())).unwrap();
    write_frame(&mut srv, &grants_frame(json!([grant_json()]))).unwrap();
    ctx.send(Ok(act(&full("navigate"), nav(), ID1))).unwrap();
    let (mut acts, mut healths) = (Vec::new(), Vec::new());
    let next = |srv: &mut UnixStream| read_frame(srv).unwrap().unwrap();
    while acts.is_empty() {
        let raw = next(&mut srv);
        let m = decode_s02(&raw);
        if m["type"] == "act" {
            acts.push(raw)
        } else {
            assert_eq!(m["type"], "health");
            healths.push(m)
        }
    }
    write_frame(&mut srv, &accept_frame(ID1, true)).unwrap();
    write_frame(
        &mut srv,
        &view_event(
            1,
            json!({"revision": 2, "window": "settings", "route": "general"}),
        ),
    )
    .unwrap();
    write_frame(&mut srv, &outcome_event(2, ID1, "succeeded")).unwrap();
    ctx.send(Ok(Cmd::Retry { id: ID1.into() })).unwrap();
    while acts.len() < 2 || healths.len() < 2 {
        let raw = next(&mut srv);
        let m = decode_s02(&raw);
        if m["type"] == "act" {
            acts.push(raw)
        } else {
            assert_eq!(m["type"], "health");
            healths.push(m)
        }
    }
    assert_eq!(acts[0], acts[1], "retry body is byte-identical on the wire");
    // A clean close needs the retry answered too: identical accept, identical outcome.
    write_frame(&mut srv, &accept_frame(ID1, true)).unwrap();
    write_frame(&mut srv, &outcome_event(3, ID1, "succeeded")).unwrap();
    let clocks: Vec<u64> = healths
        .iter()
        .map(|m| m["body"]["clock"].as_u64().unwrap())
        .collect();
    assert!(
        clocks.windows(2).all(|w| w[0] <= w[1]) && clocks[0] >= HELLO_CLOCK,
        "{clocks:?}"
    );
    ctx.send(Ok(Cmd::Close)).unwrap();
    await_write_eof(&mut srv);
    srv.shutdown(std::net::Shutdown::Write).unwrap();
    assert_eq!(h.join().unwrap(), Ok(()));
    let lines: Vec<Json> = orx
        .try_iter()
        .filter(|l| l != b"\n")
        .map(|l| serde_json::from_slice(&l).unwrap())
        .collect();
    let kinds: Vec<&str> = lines.iter().map(|l| l["type"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        [
            "hello",
            "capabilities",
            "grants",
            "accept",
            "event",
            "event",
            "accept",
            "event"
        ]
    );
}

fn await_write_eof(srv: &mut UnixStream) {
    while let Some(raw) = read_frame(srv).unwrap() {
        assert_eq!(decode_s02(&raw)["type"], "health");
    }
}

#[test]
fn real_socket_close_drains_health_sent_after_write_eof() {
    let (h, mut srv, orx, ctx, _d) = socket_pair();
    handshake(&mut srv);
    ctx.send(Ok(Cmd::Close)).unwrap();
    await_write_eof(&mut srv);
    // Deterministic race: only send after the driver's outbound EOF.
    let health = encode_msg(
        S02,
        &json!({"type":"health","body":{
            "state":"ready","clock":HELLO_CLOCK,"pending":0,
            "correlation_id":"ffffffffffffffffffffffffffffffff"}}),
    )
    .unwrap();
    write_frame(&mut srv, &health).unwrap();
    srv.shutdown(std::net::Shutdown::Write).unwrap();
    assert!(finished_within(&h, 2));
    assert_eq!(h.join().unwrap(), Ok(()));
    let lines: Vec<Json> = orx
        .try_iter()
        .map(|line| serde_json::from_slice(&line).unwrap())
        .collect();
    assert_eq!(lines.last().unwrap()["type"], "health");
}

#[test]
fn real_socket_close_still_rejects_malformed_and_truncated_frames() {
    for truncated in [false, true] {
        let (h, mut srv, _out, ctx, _d) = socket_pair();
        handshake(&mut srv);
        ctx.send(Ok(Cmd::Close)).unwrap();
        await_write_eof(&mut srv);
        if truncated {
            srv.write_all(&[0, 0, 1, 0, 1, 2, 3]).unwrap();
        } else {
            write_frame(&mut srv, b"\xa0").unwrap();
        }
        srv.shutdown(std::net::Shutdown::Write).unwrap();
        assert!(finished_within(&h, 2));
        let error = h.join().unwrap().unwrap_err();
        if truncated {
            assert!(error.contains("EOF inside control frame"), "{error}");
        }
    }
}

#[test]
fn real_socket_close_requires_bounded_peer_eof() {
    let (h, mut srv, _out, ctx, _d) = socket_pair();
    handshake(&mut srv);
    ctx.send(Ok(Cmd::Close)).unwrap();
    await_write_eof(&mut srv);
    assert!(finished_within(&h, 5));
    assert!(
        h.join()
            .unwrap()
            .unwrap_err()
            .contains("close drain timeout")
    );
}

#[test]
fn real_socket_partial_frame_eof_and_wire_violation_exit_with_error() {
    let (h, mut srv, _o, _c, _d) = socket_pair();
    write_frame(&mut srv, &hello_frame(HELLO_CLOCK, json!(["0.2"]))).unwrap();
    read_frame(&mut srv).unwrap().unwrap();
    srv.write_all(&[0, 0, 1, 0, 1, 2, 3]).unwrap();
    drop(srv);
    assert!(
        h.join()
            .unwrap()
            .unwrap_err()
            .contains("EOF inside control frame")
    );
    let (h, mut srv, _o, _c, _d) = socket_pair();
    write_frame(&mut srv, &hello_frame(HELLO_CLOCK, json!(["0.2"]))).unwrap();
    read_frame(&mut srv).unwrap().unwrap();
    write_frame(&mut srv, b"\xa0").unwrap(); // CBOR {} is not a surface message
    assert!(h.join().unwrap().is_err());
    let (h, srv, _o, _c, _d) = socket_pair();
    drop(srv);
    assert!(h.join().unwrap().unwrap_err().contains("closed"));
}

#[test]
fn outcome_needs_prior_true_accept_and_repeats_are_identical() {
    let navigate = || full("navigate");
    // outcome before any accept
    let mut p = ready_peer();
    p.command(act(&navigate(), nav(), ID1)).unwrap();
    assert!(
        p.on_frame(&outcome_event(1, ID1, "succeeded")).is_err(),
        "no accept yet"
    );
    // reject then success / any outcome
    let mut p = ready_peer();
    p.command(act(&navigate(), nav(), ID1)).unwrap();
    p.on_frame(&accept_frame(ID1, false)).unwrap();
    assert!(
        p.on_frame(&outcome_event(1, ID1, "succeeded")).is_err(),
        "reject then succeeded"
    );
    // accept flip after a retry
    let mut p = ready_peer();
    p.command(act(&navigate(), nav(), ID1)).unwrap();
    p.on_frame(&accept_frame(ID1, true)).unwrap();
    p.command(Cmd::Retry { id: ID1.into() }).unwrap();
    assert!(
        p.on_frame(&accept_frame(ID1, false)).is_err(),
        "accept flip"
    );
    // differing repeat outcome payload (same status, different error)
    let failed = |seq: u64, msg: &str| {
        s02(
            json!({"type": "event", "body": {"source": surface_id(), "kind": "action.outcome", "seq": seq, "logical_time": 1, "correlation_id": ID1,
                "payload": {"id": ID1, "correlation_id": ID1, "status": "failed", "error": {"code": "permission_denied", "message": msg, "retryable": false}}}}),
        )
    };
    let mut p = ready_peer();
    p.command(act(&navigate(), nav(), ID1)).unwrap();
    p.on_frame(&accept_frame(ID1, true)).unwrap();
    p.on_frame(&failed(1, "no")).unwrap();
    p.command(Cmd::Retry { id: ID1.into() }).unwrap();
    p.on_frame(&accept_frame(ID1, true)).unwrap();
    assert!(
        p.on_frame(&failed(2, "other")).is_err(),
        "retry outcome must equal the first"
    );
    // identical repeat after retry is accepted and the command is then answered
    let mut p = ready_peer();
    p.command(act(&navigate(), nav(), ID1)).unwrap();
    p.on_frame(&accept_frame(ID1, true)).unwrap();
    p.on_frame(&failed(1, "no")).unwrap();
    p.command(Cmd::Retry { id: ID1.into() }).unwrap();
    assert_eq!(p.unanswered(), [ID1]);
    p.on_frame(&accept_frame(ID1, true)).unwrap();
    p.on_frame(&failed(2, "no")).unwrap();
    assert!(p.unanswered().is_empty());
}

#[test]
fn pending_commands_fail_after_the_local_deadline() {
    let mut p = ready_peer();
    p.command(act(&full("navigate"), nav(), ID1)).unwrap();
    p.command(Cmd::Read {
        op: full("controls"),
        args: json!({"window": "main", "after": null, "limit": 1, "revision": null}),
        id: ID2.into(),
    })
    .unwrap();
    let now = Instant::now();
    assert!(p.check_pending(now).is_ok());
    assert!(p.check_pending(now + Duration::from_secs(5)).is_ok());
    assert!(
        p.check_pending(now + Duration::from_secs(7))
            .unwrap_err()
            .contains(ID1)
    );
    // accepted but no outcome: still pending; a fresh window starts at the accept
    p.on_frame(&accept_frame(ID1, true)).unwrap();
    assert!(
        p.check_pending(Instant::now() + Duration::from_secs(7))
            .is_err()
    );
    p.on_frame(&outcome_event(1, ID1, "succeeded")).unwrap();
    assert_eq!(p.unanswered(), [ID2], "the read still waits for read_reply");
    assert!(
        p.check_pending(Instant::now() + Duration::from_secs(7))
            .unwrap_err()
            .contains(ID2)
    );
    p.on_frame(&s02(json!({"type": "read_reply", "body": {"correlation_id": ID2, "ok": true, "value": {"revision": 1, "window": "main", "controls": [], "next": null}, "snapshot": 1}}))).unwrap();
    assert!(p.unanswered().is_empty());
    // a retry re-opens the wait for one more accept + outcome
    let mut q = ready_peer();
    q.command(act(&full("navigate"), nav(), ID1)).unwrap();
    q.on_frame(&accept_frame(ID1, false)).unwrap();
    assert!(q.unanswered().is_empty(), "a rejected act is answered");
    q.command(Cmd::Retry { id: ID1.into() }).unwrap();
    assert_eq!(q.unanswered(), [ID1]);
}

#[test]
fn operation_names_are_full_catalog_names_only() {
    let mut p = ready_peer();
    for op in [
        "navigate",
        "state",
        "softmax.app.nope",
        "softmax.app_control",
        "",
    ] {
        assert!(p.command(act(op, nav(), ID1)).is_err(), "{op}");
    }
    assert!(
        p.command(act(
            SENSITIVE,
            json!({"verb": "press", "window": "settings", "control": "x"}),
            ID1
        ))
        .is_ok()
    );
    assert!(p.command(act(&full("navigate"), nav(), ID2)).is_ok());
}

#[test]
fn duplicate_json_keys_are_refused_at_every_depth() {
    let id = |k: &str| format!(r#""{k}":"{ID1}""#);
    let ok = format!(
        r#"{{"kind":"act","operation":"softmax.app.navigate","args":{{"window":"settings"}},{}}}"#,
        id("id")
    );
    assert!(parse_cmd(ok.as_bytes()).is_ok());
    for bad in [
        format!(r#"{{"kind":"close","kind":"retry",{}}}"#, id("id")),
        format!(r#"{{"kind":"retry",{},{}}}"#, id("id"), id("id")),
        r#"{"kind":"close","kind":"close"}"#.to_string(),
        format!(
            r#"{{"kind":"act","operation":"softmax.app.navigate","args":{{"window":"settings","window":"main"}},{}}}"#,
            id("id")
        ),
        format!(
            r#"{{"kind":"act","operation":"softmax.app.navigate","args":{{"a":[{{"b":1,"b":2}}]}},{}}}"#,
            id("id")
        ),
        format!(
            r#"{{"kind":"act","operation":"softmax.app.navigate","args":{{"a":{{"b":{{"c":1,"c":1}}}}}},{}}}"#,
            id("id")
        ),
    ] {
        let e = parse_cmd(bad.as_bytes()).unwrap_err();
        assert!(e.contains("duplicate key"), "{bad}: {e}");
    }
    // Arbitrary-precision numbers (private serde map) neither trip nor mask the check.
    let big = format!(
        r#"{{"kind":"act","operation":"softmax.app.navigate","args":{{"n":123456789012345678901234567890,"m":1.5e3}},{}}}"#,
        id("id")
    );
    assert!(parse_cmd(big.as_bytes()).is_ok());
    let big_dup = format!(
        r#"{{"kind":"act","operation":"softmax.app.navigate","args":{{"n":123456789012345678901234567890,"n":1}},{}}}"#,
        id("id")
    );
    assert!(
        parse_cmd(big_dup.as_bytes())
            .unwrap_err()
            .contains("duplicate key")
    );
    assert!(
        parse_cmd(format!(r#"{{"kind":"close"}} {}"#, "{}").as_bytes()).is_err(),
        "trailing data"
    );
}

#[test]
fn logical_time_and_revision_never_go_backwards_and_bad_sources_do_not_advance_state() {
    let pl = |rev: u64| json!({"revision": rev, "window": "settings", "route": "general"});
    let mut p = ready_peer();
    p.on_frame(&view_event_at(1, 5, &surface_id(), pl(3)))
        .unwrap();
    p.on_frame(&view_event_at(2, 5, &surface_id(), pl(3)))
        .unwrap();
    assert!(
        p.on_frame(&view_event_at(3, 4, &surface_id(), pl(3)))
            .is_err(),
        "logical_time 5 -> 4"
    );
    let mut p = ready_peer();
    p.on_frame(&view_event_at(1, 5, &surface_id(), pl(3)))
        .unwrap();
    assert!(
        p.on_frame(&view_event_at(2, 6, &surface_id(), pl(2)))
            .is_err(),
        "revision 3 -> 2"
    );
    let mut p = ready_peer();
    p.on_frame(&view_event_at(1, 5, &surface_id(), pl(3)))
        .unwrap();
    let other = format!("surface:{}", "c".repeat(64));
    assert!(p.on_frame(&view_event_at(9, 99, &other, pl(50))).is_err());
    assert_eq!(
        (p.last_seq, p.last_logical, p.last_revision),
        (Some(1), 5, 3),
        "wrong source advances nothing"
    );
}

#[test]
fn blocked_stdout_fails_closed_without_stalling_the_socket_loop() {
    let (h, mut srv, _ctx, _d) = socket_pair_with(Blocked, WINDOW);
    handshake(&mut srv);
    for seq in 1..=(STDOUT_QUEUE as u64 + 100) {
        let f = view_event_at(
            seq,
            seq,
            &surface_id(),
            json!({"revision": seq, "window": "settings", "route": "general"}),
        );
        if write_frame(&mut srv, &f).is_err() {
            break;
        }
    }
    assert!(
        finished_within(&h, 3),
        "run must not hang on a blocked stdout"
    );
    assert!(
        h.join()
            .unwrap()
            .unwrap_err()
            .contains("stdout consumer stalled")
    );
}

#[test]
fn real_socket_close_with_unanswered_command_fails_naming_the_id() {
    let (otx, _orx) = sync_channel::<Vec<u8>>(64);
    let (h, mut srv, ctx, _d) = socket_pair_with(Sink(otx), Duration::from_millis(300));
    handshake(&mut srv);
    ctx.send(Ok(act(&full("navigate"), nav(), ID1))).unwrap();
    ctx.send(Ok(Cmd::Close)).unwrap();
    assert!(finished_within(&h, 3));
    let e = h.join().unwrap().unwrap_err();
    assert!(e.contains(ID1) && e.contains("no answer"), "{e}");
}
