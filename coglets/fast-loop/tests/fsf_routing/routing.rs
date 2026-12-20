use super::*;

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
