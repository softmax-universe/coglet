#[test]
fn wire_selection_is_negotiated_minor_not_local_ceiling() {
    // Default constructor: exact 0.1 even when the peer offers 0.2.
    let mut p = Peer::new(SurfaceSession::new(binding()), 0);
    assert_eq!(p.hello(json!(["0.1", "0.2"])), json!("0.1"));
    assert_eq!(p.s.wire_profile(), ContractProfile::Surface01);
    // Local 0.2 ceiling, catalog-free and with catalog: highest common minor.
    let raw = app_catalog();
    for (service_raw, label) in [(None, "bare"), (Some(raw.as_slice()), "pinned")] {
        let env = Env::new();
        let mut setup = app_setup();
        if service_raw.is_none() {
            setup.as_object_mut().unwrap().remove("supervisor_reads");
            setup["manifest"]["subscriptions"] = json!(["speech.start"]);
            setup["initial_actions"] = json!([face_action()]);
            setup["initial_effect_ids"]["actions"] = json!([FACE]);
        }
        let service = env.open(&setup, service_raw, ContractProfile::Surface02);
        for (offer, expected) in [
            (json!(["0.1", "0.2"]), "0.2"),
            (json!(["0.2"]), "0.2"),
            (json!(["0.1"]), "0.1"),
            (json!(["0.2", "0.1", "0.2"]), "0.2"),
        ] {
            let mut p = session(&service, 0);
            assert_eq!(p.hello(offer.clone()), json!(expected), "{label} {offer}");
            assert_eq!(
                p.s.wire_profile(),
                if expected == "0.2" {
                    ContractProfile::Surface02
                } else {
                    ContractProfile::Surface01
                }
            );
        }
        // A peer offering nothing common is refused, never relabeled.
        let mut p = session(&service, 0);
        let body = json!({"surface":S,"offer":{"versions":["0.3"]},"clock":1000,"correlation_id":"1".repeat(32)});
        assert_eq!(p.send("hello", body), 0);
        assert_eq!(p.out()[0]["body"]["error"]["code"], "unsupported_version");
    }
    // A local 0.1 service (default) never selects 0.2, and 0.2-only peers are refused.
    let env = Env::new();
    let service = env.open(
        &setup(ContractProfile::Surface01, &[], &[]),
        None,
        ContractProfile::Surface01,
    );
    let mut p = session(&service, 0);
    assert_eq!(p.hello(json!(["0.1", "0.2"])), json!("0.1"));
    let mut p = session(&service, 0);
    let body = json!({"surface":S,"offer":{"versions":["0.2"]},"clock":1000,"correlation_id":"1".repeat(32)});
    p.send("hello", body);
    assert_eq!(p.out()[0]["body"]["error"]["code"], "unsupported_version");
}

#[test]
fn selected_02_app_event_read_action_through_wire() {
    let raw = app_catalog();
    let env = Env::new();
    let (service, mut p) = ready_app(&env, &raw);
    // Trusted supervisor read: original op is durable and selected output validated.
    let sent = p.pump();
    let msgs: Vec<_> = sent.iter().map(|r| dec(r)).collect();
    let kinds: Vec<_> = msgs.iter().map(|m| m["type"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["read", "act", "act"], "read then ordered actions");
    assert_eq!(msgs[0]["body"]["capability"], "softmax.app.state");
    assert_eq!(
        msgs[1]["body"]["action"]["capability"],
        "expression.set_expression"
    );
    assert_eq!(
        msgs[2]["body"]["action"]["capability"],
        "softmax.app.navigate"
    );
    assert!(
        frozen_valid(&sent[1]),
        "built-in envelope remains 0.1 bytes"
    );
    assert!(!frozen_valid(&sent[2]), "new-name envelope is 0.2-only");
    assert!(!frozen_valid(&sent[0]), "new-name read is 0.2-only");
    // Selected read validation: sibling/other output rejected, valid accepted.
    let bad = |value: Value| {
        let env = Env::new();
        let (_service, mut p) = ready_app(&env, &raw);
        p.pump();
        p.send(
            "read_reply",
            json!({"correlation_id":READ,"ok":true,"value":value,"snapshot":1200}),
        )
    };
    assert_eq!(bad(json!({"revision":1,"extra":true})), -2);
    assert_eq!(bad(json!({"revision":"1"})), -2);
    assert_eq!(bad(json!({"paused":false})), -2);
    assert_eq!(
        p.send(
            "read_reply",
            json!({"correlation_id":READ,"ok":true,"value":{"revision":3},"snapshot":1200})
        ),
        0
    );
    // Event admission: exact canonical bytes retained, built-in speech unchanged.
    let event = view_event(1, None);
    assert_eq!(p.send("event", event.clone()), 0);
    assert_eq!(p.send("event", speech_event(2)), 0);
    let state = env.state();
    let saved: Vec<_> = state["private_events"]
        .as_object()
        .unwrap()
        .values()
        .map(|v| v["event"].clone())
        .collect();
    assert!(
        saved
            .iter()
            .any(|e| cbor(e).unwrap() == cbor(&event).unwrap())
    );
    assert!(saved.iter().any(|e| e["kind"] == "speech.start"));
    // Action accept + outcome with selected output validation; extra/non-empty output fails.
    let accept = json!({"id":APP,"correlation_id":"7".repeat(32),"accepted":true});
    assert_eq!(p.send("accept", accept), 0);
    let outcome = |result: Value, seq: u64| json!({"source":S,"kind":"action.outcome","seq":seq,"logical_time":1300+seq,"payload":{"id":APP,"correlation_id":"7".repeat(32),"status":"succeeded","result":result},"correlation_id":"7".repeat(32)});
    assert_eq!(
        p.send("event", outcome(json!({"x":1}), 3)),
        -2,
        "non-empty result refused"
    );
    let mut p = session(&service, 5_000);
    p.ready(
        "0.2",
        json!([face_entry(), speech_entry(), app_entry()]),
        all_app_grants(2),
    );
    let sent = p.pump();
    assert!(
        sent.iter().any(|r| dec(r)["body"]["action"]["id"] == APP),
        "retained retry at 0.2"
    );
    assert_eq!(
        p.send(
            "accept",
            json!({"id":APP,"correlation_id":"7".repeat(32),"accepted":true})
        ),
        0
    );
    assert_eq!(p.send("event", outcome(json!({}), 4)), 0);
    assert_eq!(
        env.state()["dispatches"][APP]["outcome"]["status"],
        "succeeded"
    );
}

#[test]
fn selected_02_invalid_fields_and_names_fail_closed() {
    let raw = app_catalog();
    let cases: Vec<(&str, Value, i32)> = vec![
        (
            "extra payload field",
            view_event(1, Some(("x", json!(1)))),
            -2,
        ),
        (
            "bad revision type",
            view_event(1, Some(("revision", json!("one")))),
            -2,
        ),
        (
            "unknown product event",
            {
                let mut e = view_event(1, None);
                e["kind"] = json!("softmax.app.unknown");
                e
            },
            -2,
        ),
        (
            "four components",
            {
                let mut e = view_event(1, None);
                e["kind"] = json!("softmax.app.view.changed");
                e
            },
            -2,
        ),
        (
            "prefix without component",
            {
                let mut e = view_event(1, None);
                e["kind"] = json!("softmax.app.");
                e
            },
            -2,
        ),
        (
            "wrong source",
            {
                let mut e = view_event(1, None);
                e["source"] = json!(
                    "surface:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
                );
                e
            },
            -2,
        ),
    ];
    for (label, event, expected) in cases {
        let env = Env::new();
        let (_service, mut p) = ready_app(&env, &raw);
        assert_eq!(p.send("event", event), expected, "{label}");
        assert!(p.s.is_closed(), "{label}");
    }
    // Unadvertised/ungranted product names are not authority at 0.2 either.
    let env = Env::new();
    let service = env.open(&app_setup(), Some(&raw), ContractProfile::Surface02);
    let mut p = session(&service, 0);
    assert_eq!(p.hello(json!(["0.2"])), json!("0.2"));
    let mut caps = app_entry();
    caps["actions"] = json!(["softmax.app.navigate", "softmax.app.reset"]);
    assert_eq!(p.send("capabilities", caps_for(json!([caps]))), -2);
    // Frozen-grammar negatives stay refused at selected 0.2.
    let mut p = session(&service, 0);
    p.hello(json!(["0.2"]));
    let mut entry = app_entry();
    entry["name"] = json!("softmax.app.extra.deep");
    assert_eq!(p.send("capabilities", caps_for(json!([entry]))), -2);
}
