use super::*;

/// Do not synthesize a successful pong: exercise real failure inputs through Group.
fn raw(lane: &mut Lane, input: Input) -> Vec<Effect> {
    let mut cx = Cx::at(lane.now);
    lane.group.handle(&mut lane.state, input, &mut cx).unwrap();
    cx.effects
}

fn probes(effects: &[Effect]) -> usize {
    effects
        .iter()
        .filter(|e| {
            matches!(e, Effect::Send(s)
        if s.kind == crate::step::PING && s.body["id"] == "group.raise_binding")
        })
        .count()
}

fn failed_probe() -> Input {
    Input::Undelivered {
        to: "/gate".into(),
        kind: crate::step::PING.into(),
        body: json!({"id":"group.raise_binding"}),
        failure: Failure {
            code: "unavailable".into(),
            message: "no route".into(),
            retryable: true,
        },
    }
}

#[test]
fn failed_binding_probe_waits_before_retry_even_after_restart() {
    let mut lane = Lane::new(json!({}));
    lane.job("job");
    let effects = raw(
        &mut lane,
        Input::Message(Message {
            from: "/a".into(),
            from_id: "a".into(),
            kind: "exception.raised".into(),
            body: json!({"id":"question", "about":{"job":"0"},"kind":"permission","message":"may I?"}),
        }),
    );
    assert_eq!(probes(&effects), 1);
    let id = lane.state.raised.keys().next().unwrap().clone();
    let pending = lane.state.raised[&id].body.clone();
    for _ in 0..3 {
        assert_eq!(probes(&raw(&mut lane, failed_probe())), 0);
        lane.state = serde_json::from_value(serde_json::to_value(&lane.state).unwrap()).unwrap();
    }
    lane.now += REPEAT - 1;
    assert_eq!(probes(&raw(&mut lane, Input::Timer(BEAT.into()))), 0);
    lane.now += 1;
    assert_eq!(probes(&raw(&mut lane, Input::Timer(BEAT.into()))), 1);
    assert_eq!(probes(&raw(&mut lane, failed_probe())), 0);
    assert_eq!(lane.state.raised[&id].body, pending);
    assert!(lane.state.raised[&id].sent.is_none());
    assert!(lane.state.raised[&id].binding.is_none());
    assert!(lane.state.raised[&id].is_open());
    // A successful response need not wait for the retry interval.
    let effects = raw(
        &mut lane,
        Input::Message(Message {
            from: "/gate".into(),
            from_id: "gate".into(),
            kind: crate::step::PONG.into(),
            body: json!({"id":"group.raise_binding"}),
        }),
    );
    assert!(effects.iter().any(|e| matches!(e, Effect::Send(s)
        if s.kind == "exception.raised" && s.body["id"] == id)));
    assert_eq!(
        kinds(&lane.gate(&id, &yes())),
        [("/a", "exception.handled")]
    );
}
