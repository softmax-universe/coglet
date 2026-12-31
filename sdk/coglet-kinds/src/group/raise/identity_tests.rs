use super::*;
use crate::step::Coglet;
use crate::step::{Effect, Input};

fn pending(lane: &Lane) -> String {
    lane.state.raised.keys().next().unwrap().clone()
}
fn restart(lane: &mut Lane) {
    lane.state = serde_json::from_value(serde_json::to_value(&lane.state).unwrap()).unwrap();
}

#[test]
fn moved_supervisor_completes_original_question_before_replay() {
    for route in ["/other-root/gate", "/gate"] {
        let mut lane = Lane::new(json!({}));
        lane.job("job");
        lane.raise("a", "question", json!({"job":"0"}));
        let id = pending(&lane);
        let sent = lane.state.raised[&id].sent.clone();
        restart(&mut lane);
        let out = lane.say(
            "gate",
            route,
            "exception.handled",
            json!({"id":id,"result":yes()}),
        );
        assert_eq!(kinds(&out), [("/a", "exception.handled")]);
        assert_eq!(lane.state.raised[&id].sent, sent);
        assert!(lane.state.raised[&id].answer.is_some());
    }
}

#[test]
fn member_admission_uses_persisted_id_after_move_and_reverse_move() {
    let mut lane = Lane::new(json!({}));
    lane.job("job");
    let up = lane.raise("a", "question", json!({"job":"0"}));
    let id = up[0].2["id"].as_str().unwrap().to_owned();
    for route in ["/new-root/a", "/a"] {
        restart(&mut lane);
        // No replay of the question: an ordinary message updates the trusted
        // member route; the already-pending question must follow that member.
        lane.say("a", route, crate::step::PONG, json!({"id":BEAT}));
        assert_eq!(lane.state.members["a"].path, route);
    }
    lane.say("a", "/new-root/a", crate::step::PONG, json!({"id":BEAT}));
    let out = lane.gate(&id, &yes());
    assert_eq!(kinds(&out), [("/new-root/a", "exception.handled")]);
    let out = lane.say(
        "a",
        "/new-root/a",
        "worker.done",
        json!({"id":"0","result":{"ok":1}}),
    );
    assert_eq!(kinds(&out), [("/me", "worker.done")]);
}

#[test]
fn wrong_sender_kind_question_and_alias_retarget_do_not_answer() {
    let mut lane = Lane::new(json!({}));
    lane.job("job");
    lane.raise("a", "question", json!({"job":"0"}));
    let id = pending(&lane);
    for (sender, path, kind, question) in [
        ("other", "/gate", "exception.handled", id.as_str()),
        ("gate", "/gate", "worker.done", id.as_str()),
        ("gate", "/gate", "exception.handled", "unknown"),
        ("", "/gate", "exception.handled", id.as_str()),
    ] {
        lane.say(sender, path, kind, json!({"id":question,"result":yes()}));
        assert!(lane.state.raised[&id].is_open());
    }
    // A new incarnation at the same alias cannot replace the saved binding.
    lane.say(
        "replacement",
        "/gate",
        crate::step::PONG,
        json!({"id":BEAT}),
    );
    lane.now += REPEAT;
    lane.feed(Input::Timer(BEAT.into()));
    lane.say(
        "replacement",
        "/gate",
        "exception.handled",
        json!({"id":id,"result":yes()}),
    );
    assert!(lane.state.raised[&id].is_open());
    assert_eq!(
        kinds(&lane.gate(&id, &yes())),
        [("/a", "exception.handled")]
    );
}

#[test]
fn replacement_at_member_route_has_no_admission() {
    let mut lane = Lane::new(json!({}));
    lane.job("job");
    let body = json!({"id":"q", "about":{"job":"0"},"kind":"question","message":"which?"});
    assert!(
        lane.say("replacement", "/a", "exception.raised", body)
            .is_empty()
    );
    assert!(lane.state.raised.is_empty());
    lane.say(
        "replacement",
        "/a",
        "worker.done",
        json!({"id":"0","result":{"ok":1}}),
    );
    assert_eq!(lane.state.requests.len(), 1);
}

#[test]
fn legacy_binding_missing_stays_pending_across_restart_and_repeat() {
    let mut lane = Lane::new(json!({}));
    lane.job("job");
    lane.raise("a", "question", json!({"job":"0"}));
    let id = pending(&lane);
    let mut saved = serde_json::to_value(&lane.state).unwrap();
    saved["raised"][&id]
        .as_object_mut()
        .unwrap()
        .remove("binding");
    lane.state = serde_json::from_value(saved).unwrap();
    for _ in 0..2 {
        restart(&mut lane);
        let mut cx = Cx::at(lane.now);
        lane.group
            .handle(
                &mut lane.state,
                Input::Message(Message {
                    from: "/gate".into(),
                    from_id: "gate".into(),
                    kind: "exception.handled".into(),
                    body: json!({"id":id,"result":yes()}),
                }),
                &mut cx,
            )
            .unwrap();
        assert!(
            cx.effects
                .iter()
                .any(|e| matches!(e, Effect::Log(s) if s.contains("legacy_binding_missing")))
        );
        assert!(lane.state.raised[&id].is_open());
        assert!(lane.state.raised[&id].binding.is_none());
        lane.now += REPEAT;
        lane.feed(Input::Timer(BEAT.into()));
    }
}

#[test]
fn new_question_gets_binding_before_first_send_via_existing_health_contract() {
    let mut lane = Lane::new(json!({}));
    lane.state.guarded.retain(|id, _| id != "gate");
    lane.job("job");
    let mut cx = Cx::at(lane.now);
    lane.group.handle(&mut lane.state, Input::Message(Message {
        from: "/a".into(), from_id: "a".into(), kind: "exception.raised".into(),
        body: json!({"id":"question", "about":{"job":"0"},"kind":"permission","message":"may I?"}),
    }), &mut cx).unwrap();
    assert!(cx.effects.iter().any(|e| matches!(e, Effect::Send(s) if s.kind == crate::step::PING && s.body["id"] == "group.raise_binding")));
    let id = pending(&lane);
    assert!(lane.state.raised[&id].sent.is_none());
    let out = lane.say(
        "gate",
        "/gate",
        crate::step::PONG,
        json!({"id":"group.raise_binding"}),
    );
    assert_eq!(kinds(&out), [("/gate", "exception.raised")]);
    restart(&mut lane);
    assert_eq!(
        kinds(&lane.say(
            "gate",
            "/new-root/gate",
            "exception.handled",
            json!({"id":id,"result":yes()})
        )),
        [("/a", "exception.handled")]
    );
}

#[test]
fn replaced_source_does_not_consume_original_question() {
    let mut lane = Lane::new(json!({}));
    lane.job("job");
    lane.raise("a", "question", json!({"job":"0"}));
    let id = pending(&lane);
    lane.state.members.get_mut("a").unwrap().coglet = "replacement".into();
    assert!(lane.gate(&id, &yes()).is_empty());
    assert!(lane.state.raised[&id].is_open());
}

#[test]
fn previous_raised_schema_reads_new_state_and_rollback_keeps_pending_question() {
    // Exact previous Raised layout; Source and Ours are unchanged. Unknown
    // additive fields are ignored by the previous serde reader.
    #[derive(Serialize, Deserialize)]
    struct PreviousRaised {
        body: Value,
        source: Source,
        answer: Option<Value>,
        sent: Option<(String, u64)>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ours: Option<Ours>,
    }
    let mut lane = Lane::new(json!({}));
    lane.job("job");
    lane.raise("a", "question", json!({"job":"0"}));
    let id = pending(&lane);
    let before = serde_json::to_value(&lane.state.raised[&id]).unwrap();
    let old: PreviousRaised = serde_json::from_value(before.clone()).unwrap();
    let rollback = serde_json::to_value(old).unwrap();
    for key in ["body", "source", "answer", "sent"] {
        assert_eq!(rollback[key], before[key]);
    }
    lane.state
        .raised
        .insert(id.clone(), serde_json::from_value(rollback).unwrap());
    restart(&mut lane);
    assert!(lane.gate(&id, &yes()).is_empty());
    assert!(lane.state.raised[&id].is_open());
    assert_eq!(lane.state.requests.len(), 1);
}

#[test]
fn missing_original_source_id_stays_pending() {
    let mut lane = Lane::new(json!({}));
    lane.job("job");
    lane.raise("a", "question", json!({"job":"0"}));
    let id = pending(&lane);
    if let Source::Below { coglet, .. } = &mut lane.state.raised.get_mut(&id).unwrap().source {
        coglet.clear();
    }
    assert!(lane.gate(&id, &yes()).is_empty());
    assert!(lane.state.raised[&id].is_open());
}

#[test]
fn moved_member_raises_and_gets_original_answer() {
    let mut lane = Lane::new(json!({}));
    lane.job("job");
    let up = lane.say(
        "a",
        "/other-root/a",
        "exception.raised",
        json!({
            "id":"question", "about":{"job":"0"}, "kind":"permission", "message":"may I?"
        }),
    );
    assert_eq!(kinds(&up), [("/gate", "exception.raised")]);
    let id = up[0].2["id"].as_str().unwrap();
    let out = lane.gate(id, &yes());
    assert_eq!(kinds(&out), [("/other-root/a", "exception.handled")]);
    assert_eq!(out[0].2["id"], "question");
}
