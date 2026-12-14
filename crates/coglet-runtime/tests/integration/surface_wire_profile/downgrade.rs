#[test]
fn default_and_ceiling_01_refuse_new_names_even_when_peer_offers_02() {
    // Default constructor, no service/catalog.
    let mut p = Peer::new(SurfaceSession::new(binding()), 0);
    assert_eq!(p.hello(json!(["0.1", "0.2"])), json!("0.1"));
    assert_eq!(p.send("capabilities", caps_for(json!([app_entry()]))), -2);
    // Local 0.1 catalog-free service and event/grant names.
    let env = Env::new();
    let service = env.open(
        &setup(ContractProfile::Surface01, &[], &[]),
        None,
        ContractProfile::Surface01,
    );
    for body_kind in ["caps", "grants", "event"] {
        let mut p = session(&service, 0);
        assert_eq!(p.hello(json!(["0.1", "0.2"])), json!("0.1"));
        let status = match body_kind {
            "caps" => p.send("capabilities", caps_for(json!([app_entry()]))),
            "grants" => {
                assert_eq!(p.send("capabilities", caps_for(json!([face_entry()]))), 0);
                p.send("grants", all_app_grants(1))
            }
            _ => p.send("event", view_event(1, None)),
        };
        assert_eq!(status, -2, "{body_kind}");
    }
}

#[test]
fn local_02_downgrade_keeps_face_speech_and_withholds_every_product_name() {
    let raw = app_catalog();
    let env = Env::new();
    let service = env.open(&app_setup(), Some(&raw), ContractProfile::Surface02);
    // Peer offers only 0.1: built-in advertisement/grants/event/action remain usable.
    let mut p = session(&service, 0);
    p.ready(
        "0.1",
        json!([face_entry(), speech_entry()]),
        grants(1, FACE_SPEECH, FACE_SPEECH_RES),
    );
    let sent = p.pump();
    let msgs: Vec<_> = sent.iter().map(|r| dec(r)).collect();
    assert_eq!(
        msgs.len(),
        1,
        "only Face action; app action/read stay unsent"
    );
    assert_eq!(msgs[0]["body"]["action"]["id"], FACE);
    assert!(sent.iter().all(|r| frozen_valid(r)));
    assert_eq!(p.send("event", speech_event(1)), 0);
    assert_eq!(
        p.send(
            "accept",
            json!({"id":FACE,"correlation_id":"5".repeat(32),"accepted":true})
        ),
        0
    );
    // The saved app dispatch/read stay pending but unavailable, and not rewritten.
    let state = env.state();
    assert_eq!(state["contract_profile"], "surface-0.2");
    assert_eq!(state["catalog_pin"], digest(&raw));
    assert!(
        state["dispatches"].get(APP).is_none(),
        "never prepared at 0.1"
    );
    assert_eq!(state["supervisor_reads"][READ]["attempted"], false);
    // Every product-name route is refused individually on downgraded links.
    type Refusal = (&'static str, Box<dyn Fn(&mut Peer) -> i32>);
    let refusals: Vec<Refusal> = vec![
        (
            "app entry+ops",
            Box::new(|p| p.send("capabilities", caps_for(json!([face_entry(), app_entry()])))),
        ),
        (
            "EMPTY app entry",
            Box::new(|p| {
                p.send("capabilities", caps_for(json!([face_entry(), {"name":"softmax.app","events":[],"reads":[],"actions":[],"exclusive":[],"schemas":{}}])))
            }),
        ),
        (
            "EMPTY spare entry",
            Box::new(|p| {
                p.send("capabilities", caps_for(json!([face_entry(), {"name":"softmax.app_spare","events":[],"reads":[],"actions":[],"exclusive":[],"schemas":{}}])))
            }),
        ),
        (
            "namespace-only entry",
            Box::new(|p| {
                p.send("capabilities", caps_for(json!([face_entry(), {"name":"softmax.other","events":[],"reads":[],"actions":[],"exclusive":[],"schemas":{}}])))
            }),
        ),
        (
            "resource on builtin entry",
            Box::new(|p| {
                let mut e = face_entry();
                e["exclusive"] = json!(["display.face", "softmax.app_control"]);
                p.send("capabilities", caps_for(json!([e])))
            }),
        ),
        (
            "grant app op",
            Box::new(|p| {
                assert_eq!(
                    p.send(
                        "capabilities",
                        caps_for(json!([face_entry(), speech_entry()]))
                    ),
                    0
                );
                p.send("grants", all_app_grants(epoch()))
            }),
        ),
        (
            "grant app resource",
            Box::new(|p| {
                assert_eq!(
                    p.send(
                        "capabilities",
                        caps_for(json!([face_entry(), speech_entry()]))
                    ),
                    0
                );
                p.send(
                    "grants",
                    grants(
                        epoch(),
                        FACE_SPEECH,
                        &[
                            "display.face",
                            "audio.mic",
                            "audio.speaker",
                            "softmax.app_control",
                        ],
                    ),
                )
            }),
        ),
        (
            "app event",
            Box::new(|p| {
                assert_eq!(
                    p.send(
                        "capabilities",
                        caps_for(json!([face_entry(), speech_entry()]))
                    ),
                    0
                );
                assert_eq!(
                    p.send("grants", grants(epoch(), FACE_SPEECH, FACE_SPEECH_RES)),
                    0
                );
                p.send("event", view_event(1, None))
            }),
        ),
        (
            "app read reply",
            Box::new(|p| {
                p.send(
                    "read_reply",
                    json!({"correlation_id":READ,"ok":true,"value":{"revision":1},"snapshot":1}),
                )
            }),
        ),
        (
            "app action envelope from peer",
            Box::new(|p| {
                p.send(
                    "accept",
                    json!({"id":APP,"correlation_id":"7".repeat(32),"accepted":true}),
                )
            }),
        ),
    ];
    for (label, run) in refusals {
        let mut p = session(&service, 10_000);
        assert_eq!(p.hello(json!(["0.1"])), json!("0.1"), "{label}");
        assert_eq!(run(&mut p), -2, "{label}");
        assert!(p.s.is_closed(), "{label}");
    }
    // A refusal never rewrote the stored identity or consumed the pending app work.
    let after = env.state();
    assert_eq!(after["contract_profile"], "surface-0.2");
    assert_eq!(after["catalog_pin"], digest(&raw));
    assert_eq!(after["supervisor_reads"][READ]["attempted"], false);
}

#[test]
fn downgraded_reconnect_cannot_retry_retained_app_dispatch_but_keeps_face_bytes() {
    let raw = app_catalog();
    let env = Env::new();
    let (service, mut p) = ready_app(&env, &raw);
    let first = p.pump();
    assert_eq!(first.len(), 3);
    assert_eq!(
        p.send("event", view_event(1, None)),
        0,
        "queued app event at 0.2"
    );
    assert_eq!(env.state()["private_events"].as_object().unwrap().len(), 1);
    let (face_bytes, app_bytes) = (first[1].clone(), first[2].clone());
    // Seed a real accepted retained app dispatch at 0.2, so later 0.1 rejection of
    // an outcome can only be the downgrade fence (not "never accepted").
    assert_eq!(
        p.send(
            "accept",
            json!({"id":APP,"correlation_id":"7".repeat(32),"accepted":true})
        ),
        0
    );
    assert_eq!(env.state()["dispatches"][APP]["accept"]["accepted"], true);
    let before = env.state();
    drop(p);
    // Reconnect at 0.1 with an app grant only for Face/speech.
    let mut q = session(&service, 2_000_000);
    q.ready(
        "0.1",
        json!([face_entry(), speech_entry()]),
        grants(2, FACE_SPEECH, FACE_SPEECH_RES),
    );
    let retry = q.pump();
    assert_eq!(
        retry,
        vec![face_bytes.clone()],
        "Face retry is the exact retained bytes"
    );
    assert!(
        service
            .lock()
            .unwrap()
            .prepare_dispatch(&q.s, APP, q.now)
            .is_err(),
        "retained app envelope is unavailable at 0.1"
    );
    assert_eq!(
        service
            .lock()
            .unwrap()
            .prepare_dispatch(&q.s, FACE, q.now)
            .unwrap(),
        face_bytes
    );
    assert!(q.s.pop().is_none());
    drop(q);
    // Late app accept/outcome for the retained ID cannot be recorded on 0.1.
    let mut r = session(&service, 3_000_000);
    r.ready(
        "0.1",
        json!([face_entry(), speech_entry()]),
        grants(3, FACE_SPEECH, FACE_SPEECH_RES),
    );
    assert_eq!(
        r.send(
            "accept",
            json!({"id":APP,"correlation_id":"7".repeat(32),"accepted":true})
        ),
        -2
    );
    drop(r);
    let mut r = session(&service, 4_000_000);
    r.ready(
        "0.1",
        json!([face_entry(), speech_entry()]),
        grants(4, FACE_SPEECH, FACE_SPEECH_RES),
    );
    // Fresh seq (> admitted 1) so only the profile fence can refuse it.
    let outcome = |seq: u64| json!({"source":S,"kind":"action.outcome","seq":seq,"logical_time":1999+seq,"payload":{"id":APP,"correlation_id":"7".repeat(32),"status":"succeeded","result":{}},"correlation_id":"7".repeat(32)});
    assert_eq!(r.send("event", outcome(9)), -2);
    assert!(r.s.is_closed());
    // Old 0.2 queued event cannot be restored; durable identity/record unchanged.
    let after = env.state();
    assert!(after["private_events"].as_object().unwrap().is_empty());
    assert_eq!(after["dispatches"][APP], before["dispatches"][APP]);
    assert_eq!(
        after["dispatches"][FACE]["envelope_hex"],
        before["dispatches"][FACE]["envelope_hex"]
    );
    assert_eq!(after["contract_profile"], "surface-0.2");
    assert_eq!(after["catalog_pin"], digest(&raw));
    // A fresh 0.2 reconnect needs fresh grants but reconciles the retained bytes.
    let mut s = session(&service, 5_000_000);
    s.ready(
        "0.2",
        json!([face_entry(), speech_entry(), app_entry()]),
        all_app_grants(5),
    );
    let _ = s.pump();
    assert_eq!(
        service
            .lock()
            .unwrap()
            .prepare_dispatch(&s.s, APP, s.now)
            .unwrap(),
        app_bytes,
        "same retained app bytes at 0.2"
    );
    // Positive historical receipt on selected 0.2 with a fresh seq: same ID succeeds.
    assert!(env.state()["dispatches"][APP]["outcome"].is_null());
    assert_eq!(s.send("event", outcome(10)), 0);
    assert_eq!(
        env.state()["dispatches"][APP]["outcome"]["status"],
        "succeeded"
    );
    drop((s, r));
    drop(service);
    // Recovery with the same pair still opens after downgrade history.
    let reopened = env.open(&app_setup(), Some(&raw), ContractProfile::Surface02);
    assert_eq!(
        reopened.lock().unwrap().contract_profile(),
        ContractProfile::Surface02
    );
}

#[test]
fn downgrade_denies_generic_two_component_catalog_but_default_01_keeps_it() {
    // Generic pinned two-component product catalog on default 0.1 keeps behavior.
    let game: Value = serde_json::from_slice(GAME).unwrap();
    let mut entries = Vec::new();
    for (name, resources) in game["entries"].as_object().unwrap() {
        let mut e = json!({"name":name,"events":[],"reads":[],"actions":[],"exclusive":resources,"schemas":{}});
        for (op, spec) in game["operations"].as_object().unwrap() {
            if spec["entry"] != *name {
                continue;
            }
            let d = spec["direction"].as_str().unwrap();
            e[match d {
                "event" => "events",
                "read" => "reads",
                _ => "actions",
            }]
            .as_array_mut()
            .unwrap()
            .push(json!(op));
            e["schemas"][op] = spec[if d == "read" { "output" } else { "input" }].clone();
        }
        entries.push(e);
    }
    let game_caps = json!(entries);
    let mut s01 = setup(ContractProfile::Surface01, &["game.observation"], &[]);
    let env = Env::new();
    let service = env.open(&s01, Some(GAME), ContractProfile::Surface01);
    let mut p = session(&service, 0);
    p.ready(
        "0.1",
        game_caps.clone(),
        grants(1, &["game.state", "game.move"], &["game.control"]),
    );
    // Same catalog provisioned at 0.2 and negotiated down: every game name denied,
    // including empty entries and bare resource names.
    s01["contract_profile"] = json!("surface-0.2");
    let env = Env::new();
    let service = env.open(&s01, Some(GAME), ContractProfile::Surface02);
    for caps in [
        game_caps.clone(),
        json!([{"name":"game.view","events":[],"reads":[],"actions":[],"exclusive":[],"schemas":{}}]),
        json!([{"name":"game.empty","events":[],"reads":[],"actions":[],"exclusive":[],"schemas":{}}]),
        json!([face_entry(), {"name":"speech.control","events":[],"reads":[],"actions":[],"exclusive":["game.control"],"schemas":{}}]),
    ] {
        let mut p = session(&service, 0);
        assert_eq!(p.hello(json!(["0.1"])), json!("0.1"));
        assert_eq!(p.send("capabilities", caps_for(caps)), -2);
    }
    let mut p = session(&service, 0);
    p.ready(
        "0.1",
        json!([face_entry()]),
        grants(1, &["expression.set_expression"], &["display.face"]),
    );
    // The same service/profile at negotiated 0.2 accepts the generic names again.
    let mut p = session(&service, 0);
    p.ready(
        "0.2",
        game_caps,
        grants(2, &["game.state", "game.move"], &["game.control"]),
    );
}

// ------------------------------------------------------------ daemon/socket
