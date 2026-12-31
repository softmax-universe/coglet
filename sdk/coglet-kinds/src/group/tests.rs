use super::*;
use crate::contract::WORKER;
use crate::group::host::tag;
use crate::step::Effect;
use serde_json::json;

fn group() -> Group<Simple> {
    let config = json!({"members": [{"name": "a", "revision": "r"}, {"name": "b", "revision": "r"}],
        "reports_to": "/above", "policy": {}});
    Group {
        contract: &WORKER,
        config: serde_json::from_value(config).unwrap(),
    }
}
fn feed(state: &mut State, input: Input) -> Vec<Effect> {
    feed_at(state, input, 0)
}
/// So many seconds later.
fn feed_at(state: &mut State, input: Input, later: u64) -> Vec<Effect> {
    let mut cx = Cx::at((1 + later) * SECOND);
    group().handle(state, input, &mut cx).unwrap();
    cx.effects
}
fn message(from: &str, kind: &str, body: Value) -> Input {
    Input::Message(Message {
        from: from.into(),
        from_id: from.trim_start_matches('/').into(),
        kind: kind.into(),
        body,
    })
}
fn done(about: &str, result: Value) -> Input {
    let (step, name) = about.split_once(':').unwrap();
    Input::Outcome {
        tag: tag(step, name, ""),
        result: Ok(result),
    }
}
/// What was sent to coglets, as (path, kind, body).
fn sent(effects: Vec<Effect>) -> Vec<(String, String, Value)> {
    effects
        .into_iter()
        .filter_map(|e| match e {
            Effect::Send(s) => Some((s.to, s.kind, s.body)),
            _ => None,
        })
        .collect()
}
fn info(name: &str, state: &str) -> Value {
    json!({"coglet": name, "path": format!("/{name}"), "revision": "r", "state": state})
}
fn up() -> State {
    let mut state = State::default();
    for name in ["a", "b"] {
        feed(
            &mut state,
            done(&format!("create:{name}"), info(name, "stopped")),
        );
        feed(&mut state, done(&format!("start:{name}"), json!({})));
    }
    state
}

#[test]
fn steering_follows_a_request_to_its_next_member() {
    let mut state = up();
    let job = json!({"id": "x", "spec": 1});
    let first = sent(feed(&mut state, message("/me", "worker.job", job)));
    assert_eq!(
        first,
        [(
            "/a".into(),
            "worker.job".into(),
            json!({"id": "0", "spec": 1})
        )]
    );
    let steer = message("/me", "worker.steer", json!({"id": "x", "message": "left"}));
    let steered = ("worker.steer".into(), json!({"id": "0", "message": "left"}));
    assert_eq!(
        sent(feed(&mut state, steer)),
        [("/a".into(), steered.0, steered.1)]
    );
    // Nobody else can steer it, and only its member can answer it.
    let other = message(
        "/you",
        "worker.steer",
        json!({"id": "x", "message": "right"}),
    );
    assert!(sent(feed(&mut state, other)).is_empty());
    let forged = json!({"id": "0", "result": {"ok": 1}});
    assert!(sent(feed(&mut state, message("/b", "worker.done", forged))).is_empty());

    let lost = Input::Undelivered {
        to: "/a".into(),
        kind: "worker.job".into(),
        body: json!({"id": "0"}),
        failure: Failure {
            code: "internal".into(),
            message: "unknown".into(),
            retryable: false,
        },
    };
    let kinds: Vec<_> = sent(feed(&mut state, lost))
        .into_iter()
        .map(|m| (m.0, m.1))
        .collect();
    let expect = |k: &str| ("/b".to_owned(), k.to_owned());
    // It is not certain that the first one never got it.
    let end = ("/a".to_owned(), "worker.cancel".to_owned());
    assert_eq!(kinds, [end, expect("worker.job"), expect("worker.steer")]);
}

#[test]
fn a_request_that_no_member_has_heard_of_can_be_cancelled_at_once() {
    let mut state = State::default();
    let job = |id: &str| message("/me", "worker.job", json!({"id": id}));
    let cancel = |id: &str| message("/me", "worker.cancel", json!({"id": id}));
    let given = |all: Vec<(String, String, Value)>| -> Vec<_> {
        let jobs = all.into_iter().filter(|(_, kind, _)| kind == "worker.job");
        jobs.map(|(to, _, body)| (to, body["id"].clone())).collect()
    };
    // No member is up yet.
    assert!(sent(feed(&mut state, job("x"))).is_empty());
    assert!(sent(feed(&mut state, job("y"))).is_empty());
    // What it is told waits with it, and nobody else can end it.
    let steer = message("/me", "worker.steer", json!({"id": "x", "message": "left"}));
    assert!(sent(feed(&mut state, steer)).is_empty());
    let other = message("/you", "worker.cancel", json!({"id": "x"}));
    assert!(sent(feed(&mut state, other)).is_empty());
    let answer = sent(feed(&mut state, cancel("x")));
    assert_eq!(answer.len(), 1);
    let (to, kind, body) = &answer[0];
    assert_eq!((&**to, &**kind), ("/me", "worker.done"));
    assert_eq!(body["id"], "x");
    assert_eq!(body["result"]["error"]["code"], "cancelled");
    assert!(sent(feed(&mut state, cancel("x"))).is_empty());

    // Only the other one is ever given to a member.
    feed(&mut state, done("create:a", info("a", "stopped")));
    let first = given(sent(feed(&mut state, done("start:a", json!({})))));
    assert_eq!(first, [("/a".to_owned(), json!("1"))]);
    // That member may have begun, so whoever has the request next says when it is over.
    state.repeat("a", |_| true);
    let r = &state.requests[&1];
    assert_eq!((&r.member, r.attempts), (&None, 0));
    let again = sent(feed(&mut state, cancel("y")));
    assert!(again.iter().all(|(to, _, _)| to != "/me"));
    assert_eq!(state.requests.len(), 1);
}

#[test]
fn cancellation_at_capacity_follows_a_request_while_members_restart() {
    let mut state = up();
    feed(&mut state, message("/me", "worker.job", json!({"id": "x"})));
    state.repeat("a", |_| true);
    for member in state.members.values_mut() {
        member.status = Status::Starting;
    }
    let mut group = group();
    group.config.max_bytes = state.bytes();
    let mut cx = Cx::at(SECOND);
    group
        .handle(
            &mut state,
            message("/me", "worker.cancel", json!({"id": "x"})),
            &mut cx,
        )
        .unwrap();
    assert!(sent(cx.effects).is_empty());
    // Persistence uses the existing follows array, with no new state fields.
    let saved = serde_json::to_value(&state).unwrap();
    let mut state: State = serde_json::from_value(saved).unwrap();
    state.members.get_mut("b").unwrap().status = Status::Up;
    let mut cx = Cx::at(SECOND);
    group.refresh(&mut state, &mut cx);
    let replay: Vec<_> = sent(cx.effects)
        .into_iter()
        .filter(|m| m.0 == "/b")
        .collect();
    assert_eq!(
        replay,
        [
            ("/b".into(), "worker.job".into(), json!({"id": "0.1"})),
            ("/b".into(), "worker.cancel".into(), json!({"id": "0.1"})),
        ]
    );
}

#[test]
fn cancellation_at_capacity_survives_current_member_failure() {
    let mut state = up();
    feed(&mut state, message("/me", "worker.job", json!({"id": "x"})));
    let mut group = group();
    group.config.max_bytes = state.bytes();
    group.config.policy.event_failures = 0;
    let cancel = json!({"id": "x", "moved": false, "extra": "keep when forwarded"});
    let mut cx = Cx::at(SECOND);
    group
        .handle(&mut state, message("/me", "worker.cancel", cancel), &mut cx)
        .unwrap();
    assert_eq!(
        sent(cx.effects),
        [(
            "/a".into(),
            "worker.cancel".into(),
            json!({"id": "0", "moved": false, "extra": "keep when forwarded"}),
        )]
    );
    let mut cx = Cx::at(SECOND);
    group
        .handle(&mut state, Input::Fault(failed("e", 0)), &mut cx)
        .unwrap();
    let replay: Vec<_> = sent(cx.effects)
        .into_iter()
        .filter(|m| m.0 == "/b")
        .collect();
    assert_eq!(
        replay,
        [
            ("/b".into(), "worker.job".into(), json!({"id": "0.1"})),
            ("/b".into(), "worker.cancel".into(), json!({"id": "0.1"})),
        ]
    );
}

#[test]
fn cancellation_at_capacity_is_bounded_and_steering_is_not_retained() {
    let mut state = up();
    feed(&mut state, message("/me", "worker.job", json!({"id": "x"})));
    let mut group = group();
    group.config.max_bytes = state.bytes();
    for n in 0..100 {
        let mut cancel = json!({"id": "x", "extra": "x".repeat(n)});
        if n % 3 != 0 {
            cancel["moved"] = (n % 3 == 2).into();
        }
        group
            .handle(
                &mut state,
                message("/me", "worker.cancel", cancel),
                &mut Cx::at(SECOND),
            )
            .unwrap();
    }
    assert_eq!(
        state.requests[&0].follows,
        [
            ("worker.cancel".into(), json!({"id": "0"})),
            ("worker.cancel".into(), json!({"id": "0", "moved": true})),
        ]
    );
    let before = state.bytes();
    let steer = json!({"id": "x", "message": "left"});
    let mut cx = Cx::at(SECOND);
    group
        .handle(&mut state, message("/me", "worker.steer", steer), &mut cx)
        .unwrap();
    assert_eq!(state.bytes(), before);
    assert_eq!(
        sent(cx.effects),
        [(
            "/a".into(),
            "worker.steer".into(),
            json!({"id": "0", "message": "left"}),
        )]
    );
}

#[test]
fn cancellation_at_capacity_stays_bounded_across_reassignments() {
    let mut state = up();
    feed(&mut state, message("/me", "worker.job", json!({"id": "x"})));
    let mut group = group();
    group.config.max_bytes = state.bytes();
    let mut replay = Vec::new();
    for _ in 0..4 {
        for moved in [false, true] {
            let cancel = json!({"id": "x", "moved": moved});
            let input = message("/me", "worker.cancel", cancel);
            group
                .handle(&mut state, input, &mut Cx::at(SECOND))
                .unwrap();
        }
        // The other member takes over, under another id.
        let (with, _) = state.requests[&0].member.clone().unwrap();
        for (name, member) in &mut state.members {
            member.status = match *name == with {
                true => Status::Starting,
                false => Status::Up,
            };
        }
        state.repeat(&with, |_| true);
        let mut cx = Cx::at(SECOND);
        group.refresh(&mut state, &mut cx);
        replay = sent(cx.effects);
    }
    assert_eq!(state.requests[&0].follows.len(), 2);
    let id = json!("0.4");
    let replay: Vec<_> = replay.iter().filter(|m| m.2["id"] == id).collect();
    let kinds: Vec<_> = replay.iter().map(|m| (&*m.1, &m.2["moved"])).collect();
    assert_eq!(
        kinds,
        [
            ("worker.job", &Value::Null),
            ("worker.cancel", &Value::Null),
            ("worker.cancel", &json!(true)),
        ]
    );
}

#[test]
fn an_untold_request_is_cancelled_at_capacity() {
    let mut state = State::default();
    feed(&mut state, message("/me", "worker.job", json!({"id": "x"})));
    let mut group = group();
    group.config.max_bytes = state.bytes();
    let mut cx = Cx::at(SECOND);
    group
        .handle(
            &mut state,
            message("/me", "worker.cancel", json!({"id": "x"})),
            &mut cx,
        )
        .unwrap();
    let replies = sent(cx.effects);
    assert_eq!(replies.len(), 1);
    assert_eq!((&*replies[0].0, &*replies[0].1), ("/me", "worker.done"));
    assert_eq!(replies[0].2["id"], "x");
    assert_eq!(replies[0].2["result"]["error"]["code"], "cancelled");
    assert!(state.requests.is_empty());
}

#[test]
fn a_member_without_good_code_goes_back_to_that_of_another() {
    for (proved, want) in [("old", "old"), ("r", "r")] {
        let mut state = up();
        state.members.get_mut("b").unwrap().good = Some(proved.into());
        // The first failure may be chance.
        for (n, want) in ["r", want].into_iter().enumerate() {
            feed(&mut state, Input::Fault(failed("e", n)));
            assert_eq!(state.members["a"].want, want);
        }
    }
}

fn failed(event: &str, n: usize) -> Fault {
    Fault {
        coglet: "a".into(),
        revision: "r".into(),
        reason: "?".into(),
        event_id: event.into(),
        fault_id: format!("f{n}"),
    }
}

#[test]
fn code_is_taken_back_before_an_event_is_dropped() {
    let mut state = up();
    state.members.get_mut("a").unwrap().good = Some("old".into());
    let mut group = group();
    group.config.policy.event_failures = 1;
    let mut cx = Cx::at(SECOND);
    let fault = Input::Fault(failed("e", 0));
    group.handle(&mut state, fault, &mut cx).unwrap();
    assert_eq!(state.members["a"].want, "old");
}

#[test]
fn code_that_fails_all_the_time_is_taken_back() {
    let mut state = up();
    state.members.get_mut("a").unwrap().good = Some("old".into());
    // At another event each time.
    for n in 0..=8 {
        assert_eq!(state.members["a"].want, "r");
        feed_at(
            &mut state,
            Input::Fault(failed(&format!("e{n}"), n)),
            n as u64,
        );
    }
    assert_eq!(state.members["a"].want, "old");
    // The old code answers for its own failures only, so it keeps its state.
    let coglet = state.members["a"].coglet.clone();
    let mut fault = failed("x", 9);
    fault.revision = "old".into();
    feed(&mut state, Input::Fault(fault));
    assert_eq!(state.members["a"].coglet, coglet);
}

#[test]
fn whoever_chose_code_hears_once_that_it_is_not_kept() {
    let mut state = up();
    let mut news = Vec::new();
    for name in ["a", "b"] {
        state.members.get_mut(name).unwrap().good = Some("old".into());
        for n in 0..3 {
            let mut fault = failed("e", n);
            fault.coglet = name.into();
            news.extend(sent(feed(&mut state, Input::Fault(fault))));
            if state.members[name].want == "old" {
                break;
            }
        }
        assert_eq!(state.members[name].want, "old");
    }
    news.retain(|m| m.1 == NOT_KEPT);
    assert_eq!(news.len(), 1);
    assert_eq!(
        (news[0].0.as_str(), &news[0].2["code"]),
        ("/above", &json!("r"))
    );
    // Somebody else may have chosen the next configuration, and hears it for that.
    let mut group = group();
    group.config.digest = "other".into();
    let mut later = |n: u64| {
        let mut cx = Cx::at(n * SECOND);
        let nothing = Input::Timer("nothing".into());
        group.handle(&mut state, nothing, &mut cx).unwrap();
        let mut news = sent(cx.effects);
        news.retain(|m| m.1 == NOT_KEPT);
        news
    };
    let news = later(50);
    assert_eq!(news.len(), 1);
    assert_eq!(news[0].2["since"], 50 * SECOND);
    assert!(later(51).is_empty());
}

#[test]
fn code_that_the_host_refuses_is_lent_once() {
    let mut state = up();
    state.members.get_mut("b").unwrap().good = Some("old".into());
    for n in 0..4 {
        feed(&mut state, Input::Fault(failed("e", n)));
        let want = if n == 1 { "old" } else { "r" };
        assert_eq!(state.members["a"].want, want, "{n}");
        let failure = Failure {
            code: "invalid_argument".into(),
            message: String::new(),
            retryable: false,
        };
        let tag = tag("code", "a", "old");
        if n == 1 {
            feed(
                &mut state,
                Input::Outcome {
                    tag,
                    result: Err(failure),
                },
            );
            assert_eq!(state.members["a"].want, "r");
        }
    }
}

#[test]
fn a_request_stays_with_a_member_that_lost_an_event() {
    let mut state = up();
    let job = json!({"id": "x", "spec": 1});
    feed(&mut state, message("/me", "worker.job", job));
    let steer = json!({"id": "x", "message": "left"});
    feed(&mut state, message("/me", "worker.steer", steer));
    let mut n = 0;
    let mut drop_one = |state: &mut State| {
        let mut all = Vec::new();
        for _ in 0..2 {
            n += 1;
            let fault = Fault {
                coglet: "a".into(),
                revision: "r".into(),
                reason: "?".into(),
                event_id: format!("e{}", (n - 1) / 2),
                fault_id: format!("f{n}"),
            };
            all.extend(sent(feed(state, Input::Fault(fault))));
            all.extend(sent(feed(state, done("start:a", json!({})))));
        }
        all.into_iter().map(|m| (m.0, m.1)).collect::<Vec<_>>()
    };
    let to = |path: &str, kind: &str| (path.to_owned(), kind.to_owned());
    let news = json!({"id": "0", "update": 1});
    let raised = json!({"id": "e", "about": {"job": "0"}, "kind": "question", "message": "?"});
    let raised = message("/a", "exception.raised", raised);
    // Whatever it says about it will do.
    for sign in [message("/a", "worker.progress", news.clone()), raised] {
        feed(&mut state, sign);
        // Nothing goes to b, which has nothing to do.
        let again = [to("/a", "worker.job"), to("/a", "worker.steer")];
        assert_eq!(drop_one(&mut state), again);
        assert_eq!(state.requests[&0].attempts, 1);
    }
    // Nothing was heard of it since, so it may be what the member fails on.
    let open = serde_json::to_value(&state).unwrap();
    let mut moved = vec![to("/a", "worker.cancel")];
    moved.extend(["worker.job", "worker.steer"].map(|kind| to("/b", kind)));
    assert_eq!(drop_one(&mut state), moved);
    assert_eq!(state.requests[&0].attempts, 2);

    // It says something each time and fails all the same. That does not go on for ever.
    let mut state: State = serde_json::from_value(open).unwrap();
    feed(&mut state, message("/a", "worker.progress", news.clone()));
    assert_eq!(drop_one(&mut state).len(), 2);
    feed(&mut state, message("/a", "worker.progress", news));
    assert_eq!(drop_one(&mut state), moved);
}

/// The job of a member goes to another one, because a message to it was not delivered.
fn lose(state: &mut State, from: &str, id: &str) -> Vec<(String, String, Value)> {
    // Those that were looked at after the last time run.
    for name in ["a", "b"] {
        if state.members[name].status == Status::Starting {
            feed(state, done(&format!("start:{name}"), json!({})));
        }
    }
    let lost = Input::Undelivered {
        to: from.into(),
        kind: "worker.job".into(),
        body: json!({"id": id}),
        failure: Failure {
            code: "internal".into(),
            message: "unknown".into(),
            retryable: false,
        },
    };
    sent(feed(state, lost))
}

#[test]
fn a_late_answer_of_an_earlier_member_ends_nothing() {
    let mut state = up();
    let job = json!({"id": "x", "spec": 1});
    feed(&mut state, message("/me", "worker.job", job));
    let told = |path: &str, kind: &str, body: Value| (path.to_owned(), kind.to_owned(), body);
    let moved = |id: &str| json!({"id": id, "moved": true});
    let expect = [
        told("/a", "worker.cancel", moved("0")),
        told("/b", "worker.job", json!({"id": "0.1", "spec": 1})),
    ];
    assert_eq!(lose(&mut state, "/a", "0"), expect);
    // It comes back to a, which still ends what it had before.
    let expect = [
        told("/b", "worker.cancel", moved("0.1")),
        told("/a", "worker.job", json!({"id": "0.2", "spec": 1})),
    ];
    assert_eq!(lose(&mut state, "/b", "0.1"), expect);
    let failure = json!({"code": "cancelled", "message": "", "retryable": false});
    let late = |id: &str| json!({"id": id, "result": {"error": failure}});
    for (from, id) in [("/a", "0"), ("/b", "0.1"), ("/a", "0.1"), ("/a", "0.02")] {
        let late = message(from, "worker.done", late(id));
        assert_eq!(sent(feed(&mut state, late)), []);
    }
    // Nor does a message to it that comes back late.
    assert_eq!(lose(&mut state, "/a", "0"), []);
    let steer = message("/me", "worker.steer", json!({"id": "x", "message": "left"}));
    let steered = json!({"id": "0.2", "message": "left"});
    assert_eq!(
        sent(feed(&mut state, steer)),
        [told("/a", "worker.steer", steered)]
    );
    // Three had it, which is enough. The last one is to stop as well.
    let up = lose(&mut state, "/a", "0.2");
    assert_eq!((up[0].0.as_str(), up[0].1.as_str()), ("/me", "worker.done"));
    assert_eq!(up[1..], [told("/a", "worker.cancel", json!({"id": "0.2"}))]);
    assert!(state.requests.is_empty());
}

#[test]
fn a_member_that_answers_forgets_what_it_may_hear_once_more() {
    for repeats in [0, 1] {
        let mut state = up();
        feed(&mut state, message("/me", "worker.job", json!({"id": "x"})));
        state.requests.get_mut(&0).unwrap().repeats = repeats;
        let over = message("/a", "worker.done", json!({"id": "0", "result": {"ok": 1}}));
        let mut to: Vec<_> = sent(feed(&mut state, over))
            .into_iter()
            .map(|m| (m.0, m.1))
            .collect();
        to.sort();
        let mut expect = vec![("/me".to_owned(), "worker.done".to_owned())];
        if repeats > 0 {
            expect.insert(0, ("/a".into(), "worker.cancel".into()));
        }
        assert_eq!(to, expect);
    }
}

#[test]
fn work_handed_out_once_more_keeps_its_name_at_the_same_member() {
    let mut state = up();
    feed(&mut state, message("/me", "worker.job", json!({"id": "x"})));
    let r = state.requests.get_mut(&0).unwrap();
    (r.heard, r.again, r.repeats) = (true, true, 2);
    state.repeat("a", |_| true);
    let r = &state.requests[&0];
    assert_eq!((r.heard, r.again, r.repeats), (false, false, 0));
    // The oldest member with the least to do is the same one.
    let again = sent(feed(&mut state, message("/a", PONG, json!({}))));
    let job = ("/a".to_owned(), "worker.job".to_owned(), json!({"id": "0"}));
    assert_eq!(again, [job]);
    state.repeat("a", |_| true);
    state.members.get_mut("a").unwrap().status = Status::GivenUp;
    let next = sent(feed(&mut state, message("/a", PONG, json!({}))));
    let job = (
        "/b".to_owned(),
        "worker.job".to_owned(),
        json!({"id": "0.1"}),
    );
    assert_eq!(next, [job], "the one that was given up hears nothing");
}

#[test]
fn a_silent_member_is_looked_at() {
    let mut state = up();
    for _ in 0..2 {
        let pings = sent(feed(&mut state, Input::Timer(BEAT.into())));
        assert_eq!(pings.len(), 2);
        feed(&mut state, message("/b", PONG, json!({"id": BEAT})));
    }
    feed(&mut state, Input::Timer(BEAT.into()));
    assert_eq!(state.members["a"].status, Status::Starting);
    assert_eq!(state.members["b"].status, Status::Up);
    // A fault nobody reported yet is not restarted blindly.
    feed(&mut state, done("read:a", info("a", "faulted")));
    assert_eq!(state.members["a"].status, Status::Starting);
    let effects = feed(&mut state, done("read:a", info("a", "stopped")));
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::Call { capability, .. } if capability == "coglet.start"))
    );
}

#[test]
fn new_code_gets_its_chance_when_the_code_before_it_fails_for_good() {
    let mut group = group();
    group.config.policy.failures = 0;
    group.config.policy.replacements = 0;
    let mut state = up();
    let mut step = |group: &Group<Simple>, input| {
        let mut cx = Cx::at(SECOND);
        group.handle(&mut state, input, &mut cx).unwrap();
        (cx.effects, state.members["a"].status)
    };
    // The owner repairs the code. Before the member has it, the old one fails.
    group.config.members[0].revision = "r2".into();
    step(&group, message("/b", PONG, json!({"id": BEAT})));
    let fault = |id: &str, revision: &str| {
        Input::Fault(Fault {
            coglet: "a".into(),
            revision: revision.into(),
            reason: "?".into(),
            event_id: id.into(),
            fault_id: id.into(),
        })
    };
    let (_, status) = step(&group, fault("1", "r"));
    assert_eq!(status, Status::Starting);
    step(&group, done("read:a", info("a", "faulted")));
    let (effects, _) = step(&group, done("start:a", json!({})));
    let brings = effects.iter().any(|e| {
        matches!(e, Effect::Call { capability, args, .. }
            if capability == "coglet.set_code" && args["revision"] == "r2")
    });
    assert!(brings, "{effects:?}");
    // If that fails too, nothing is left to try.
    let (_, status) = step(&group, fault("2", "r2"));
    assert_eq!(status, Status::GivenUp);
}

/// How long after this step the next beat comes, if the step set one.
fn next_beat(effects: &[Effect]) -> Option<u64> {
    effects.iter().rev().find_map(|e| match e {
        Effect::Timer { name, at } if name == BEAT => Some(at - SECOND),
        _ => None,
    })
}

#[test]
fn beats_are_rare_while_all_is_well() {
    let (busy, idle) = (Some(60 * SECOND), Some(600 * SECOND));
    let mut state = up();
    let beat = || Input::Timer(BEAT.into());
    let pong = |from| message(from, PONG, json!({"id": BEAT}));
    let job = |id| message("/me", "worker.job", json!({"id": id, "spec": 1}));
    // The next one is close until the last member has answered.
    let quiet = |state: &mut State| {
        assert_eq!(next_beat(&feed(state, beat())), busy);
        assert_eq!(next_beat(&feed(state, pong("/a"))), None);
        assert_eq!(next_beat(&feed(state, pong("/b"))), idle);
        assert_eq!(next_beat(&feed(state, pong("/b"))), None, "nobody asked");
    };
    quiet(&mut state);

    // Work that a member gets brings it closer, once.
    assert_eq!(next_beat(&feed(&mut state, job("x"))), busy);
    assert_eq!(next_beat(&feed(&mut state, job("y"))), None);
    assert_eq!(next_beat(&feed(&mut state, job("waits"))), None);
    quiet(&mut state);
    // What members say about it does not, but work that waited does.
    let news = |kind, id| {
        let body = json!({"id": id, "update": {}, "result": {}});
        message(if id == "1" { "/b" } else { "/a" }, kind, body)
    };
    assert_eq!(
        next_beat(&feed(&mut state, news("worker.progress", "0"))),
        None
    );
    assert_eq!(next_beat(&feed(&mut state, news("worker.done", "0"))), busy);
    quiet(&mut state);
    for id in ["1", "2"] {
        assert_eq!(next_beat(&feed(&mut state, news("worker.done", id))), None);
    }
    assert!(state.requests.is_empty());
    quiet(&mut state);

    // An answer does not put off the look at new work.
    feed(&mut state, beat());
    feed(&mut state, pong("/a"));
    feed(&mut state, job("z"));
    assert_eq!(next_beat(&feed(&mut state, pong("/b"))), None);
    quiet(&mut state);
}

#[test]
fn a_member_with_a_request_is_asked_more_often_than_one_without() {
    let (busy, open, idle) = (60 * SECOND, 300 * SECOND, 600 * SECOND);
    let mut group = group();
    group.config.open_heartbeat_us = Some(open);
    let mut state = up();
    let job = message("/me", "worker.job", json!({"id": "x", "spec": 1}));
    let done = message("/a", "worker.done", json!({"id": "0", "result": {}}));
    for (input, pace) in [(None, idle), (Some(job), open), (Some(done), idle)] {
        let mut feed = |input| {
            let mut cx = Cx::at(SECOND);
            group.handle(&mut state, input, &mut cx).unwrap();
            next_beat(&cx.effects)
        };
        input.map(&mut feed);
        assert_eq!(feed(Input::Timer(BEAT.into())), Some(busy));
        feed(message("/a", PONG, json!({"id": BEAT})));
        let last = feed(message("/b", PONG, json!({"id": BEAT})));
        assert_eq!(last, Some(pace));
    }
    assert!(state.requests.is_empty());
}

#[test]
fn a_silent_member_with_a_request_is_noticed_in_time() {
    let (busy, idle) = (60 * SECOND, 600 * SECOND);
    let group = group();
    let mut state = up();
    let at = |state: &mut State, now, input| {
        group.handle(state, input, &mut Cx::at(now)).unwrap();
    };
    let job = message("/me", "worker.job", json!({"id": "x", "spec": 1}));
    at(&mut state, SECOND, job);
    let mut silent = None;
    while state.members["a"].status == Status::Up {
        let now = state.next_beat;
        at(&mut state, now, Input::Timer(BEAT.into()));
        for member in ["/a", "/b"] {
            if member == "/b" || silent.is_none() {
                at(&mut state, now, message(member, PONG, json!({"id": BEAT})));
            }
        }
        // Right after it answered for the last time.
        let since = *silent.get_or_insert(now);
        assert!(now <= since + idle + 2 * busy, "too late");
    }
}

#[test]
fn a_request_is_taken_back_in_time_also_between_rare_beats() {
    let mut group = group();
    let patience = 200 * SECOND;
    group.config.policy.patience_us = patience;
    let mut state = up();
    let at = |state: &mut State, now, input| {
        let mut cx = Cx::at(now);
        group.handle(state, input, &mut cx).unwrap();
        sent(cx.effects)
    };
    let given = SECOND;
    let job = message("/me", "worker.job", json!({"id": "x", "spec": 1}));
    at(&mut state, given, job);
    let mut beats = 0;
    loop {
        let now = state.next_beat;
        assert!(now <= given + patience + 1, "too late");
        beats += 1;
        let effects = at(&mut state, now, Input::Timer(BEAT.into()));
        if effects.iter().any(|(_, kind, _)| kind == "worker.job") {
            break;
        }
        for member in ["/a", "/b"] {
            at(&mut state, now, message(member, PONG, json!({"id": BEAT})));
        }
    }
    assert_eq!(beats, 2, "one after the job came, one to take it back");
}

#[test]
fn new_code_of_the_guarded_coglet_proves_itself_at_the_normal_pace() {
    let (busy, idle) = (60 * SECOND, 600 * SECOND);
    let mut group = group();
    group.config.members.clear();
    group.config.guards = vec!["/lane".into()];
    let mut state = State::default();
    let pong = || {
        Input::Message(Message {
            from: "/lane".into(),
            from_id: "lane".into(),
            kind: PONG.into(),
            body: json!({"id": BEAT}),
        })
    };
    group.handle(&mut state, pong(), &mut Cx::at(1)).unwrap();
    for revision in ["o1", "o2"] {
        let info = json!({"coglet": "lane", "path": "/lane", "revision": revision,
            "state": "running"});
        let mut seen = None;
        while state.guarded["lane"].good.as_deref() != Some(revision) {
            let now = state.next_beat;
            let read = done(&format!("read:{GUARDED}lane"), info.clone());
            for input in [Input::Timer(BEAT.into()), read, pong()] {
                group.handle(&mut state, input, &mut Cx::at(now)).unwrap();
            }
            seen.get_or_insert(now);
            assert!(now <= seen.unwrap() + 2 * busy);
        }
        // Proved, so nothing is left to watch closely.
        let now = state.next_beat;
        let beat = Input::Timer(BEAT.into());
        group.handle(&mut state, beat, &mut Cx::at(now)).unwrap();
        group.handle(&mut state, pong(), &mut Cx::at(now)).unwrap();
        assert_eq!(state.next_beat, now + idle);
    }
}

#[test]
fn an_overdue_beat_comes_at_the_normal_pace() {
    let mut state = up();
    feed(&mut state, Input::Timer(BEAT.into()));
    let mut cx = Cx::at(state.next_beat + 60 * SECOND);
    let other = Input::Timer("other".into());
    group().handle(&mut state, other, &mut cx).unwrap();
    assert_eq!(state.next_beat, cx.now + 60 * SECOND);
}

#[test]
fn a_failed_host_request_is_tried_again() {
    let mut state = State::default();
    feed(&mut state, Input::Timer(BEAT.into()));
    let failure = Failure {
        code: "unavailable".into(),
        message: String::new(),
        retryable: true,
    };
    let failed = Input::Outcome {
        tag: tag("create", "a", ""),
        result: Err(failure),
    };
    let effects = feed(&mut state, failed);
    let Some(Effect::Timer { name, .. }) = effects.last() else {
        panic!("no timer in {effects:?}");
    };
    let again = feed(&mut state, Input::Timer(name.clone()));
    assert!(
        again
            .iter()
            .any(|e| matches!(e, Effect::Call { capability, .. } if capability == "coglet.create"))
    );
}

/// The requests made of the host, as (capability, args).
fn asked(effects: &[Effect]) -> Vec<(String, Value)> {
    let call = |e: &Effect| match e {
        Effect::Call {
            capability, args, ..
        } => Some((capability.clone(), args.clone())),
        _ => None,
    };
    effects.iter().filter_map(call).collect()
}
fn failure(code: &str) -> Failure {
    Failure {
        code: code.into(),
        message: String::new(),
        retryable: code == "unavailable",
    }
}

#[test]
fn a_start_that_fails_after_the_event_was_settled_is_repeated() {
    let mut state = up();
    let fault = Fault {
        coglet: "a".into(),
        revision: "r".into(),
        reason: "trap".into(),
        event_id: "e1".into(),
        fault_id: "f1".into(),
    };
    let effects = feed(&mut state, Input::Fault(fault.clone()));
    let names = |effects: &[Effect]| asked(effects).into_iter().map(|a| a.0).collect::<Vec<_>>();
    assert_eq!(names(&effects), ["coglet.redeliver", "coglet.start"]);
    assert!(asked(&feed(&mut state, Input::Fault(fault))).is_empty());
    let settled = Input::Outcome {
        tag: tag("keep", "a", "e1"),
        result: Ok(json!({})),
    };
    feed(&mut state, settled);
    let failed = Input::Outcome {
        tag: tag("start", "a", ""),
        result: Err(failure("unavailable")),
    };
    feed(&mut state, failed);
    feed(&mut state, Input::Timer("look:a".into()));
    let effects = feed(&mut state, done("read:a", info("a", "faulted")));
    assert_eq!(names(&effects), ["coglet.start"]);
}

#[test]
fn a_late_refusal_is_about_the_code_it_names() {
    let mut state = up();
    let mut group = group();
    for revision in ["r2", "r3"] {
        group.config.members[0].revision = revision.into();
        let mut cx = Cx::at(SECOND);
        let other = Input::Timer("other".into());
        group.handle(&mut state, other, &mut cx).unwrap();
        assert_eq!(asked(&cx.effects)[0].1["revision"], revision);
    }
    let refused = Input::Outcome {
        tag: tag("code", "a", "r2"),
        result: Err(failure("invalid_argument")),
    };
    group
        .handle(&mut state, refused, &mut Cx::at(SECOND))
        .unwrap();
    assert_eq!(state.members["a"].want, "r3");
    // The configuration no longer names r2, so there is nothing to remember.
    assert!(!state.rejected.contains("r3"));
}

#[test]
fn requests_beyond_the_limit_are_refused() {
    let mut state = State::default();
    let big = "x".repeat(600_000);
    for id in ["1", "2"] {
        let job = json!({"id": id, "spec": big});
        let effects = feed(&mut state, message("/me", "worker.job", job));
        let answers = sent(effects);
        assert_eq!(answers.is_empty(), id == "1");
        if let Some((to, _, body)) = answers.first() {
            assert_eq!((to.as_str(), &body["id"]), ("/me", &json!("2")));
            assert_eq!(body["result"]["error"]["code"], "resource_exhausted");
        }
    }
}

#[test]
fn the_guard_leaves_a_repaired_or_stopped_coglet_alone() {
    let mut group = group();
    group.config.guards = vec!["/lane".into()];
    let mut state = up();
    let feed = |state: &mut State, input| {
        let mut cx = Cx::at(SECOND);
        group.handle(state, input, &mut cx).unwrap();
        asked(&cx.effects)
            .into_iter()
            .map(|a| a.0)
            .collect::<Vec<_>>()
    };
    let seen = |revision: &str, now: &str, path: &str| Input::Outcome {
        tag: tag("read", &format!("{GUARDED}o"), ""),
        result: Ok(json!({"coglet": "o", "path": path, "revision": revision, "state": now})),
    };
    for (n, revision, now) in [
        (1, "o2", "faulted"),
        (2, "o3", "faulted"),
        (3, "o3", "stopped"),
    ] {
        let fault = Fault {
            coglet: "o".into(),
            revision: "o2".into(),
            reason: "trap".into(),
            event_id: format!("e{n}"),
            fault_id: format!("f{n}"),
        };
        // It looks before it acts.
        assert_eq!(feed(&mut state, Input::Fault(fault)), ["coglet.read"]);
        let asked = feed(&mut state, seen(revision, now, "/lane"));
        let expected: &[&str] = match now {
            "faulted" => &["coglet.redeliver", "coglet.start"],
            _ => &[],
        };
        assert_eq!(asked, expected);
        assert_eq!(state.guarded["o"].want, revision);
    }
    // The late report of a former member led to the wrong coglet.
    feed(&mut state, seen("o3", "stopped", "/lane/a"));
    assert!(state.guarded.is_empty());
}

fn guards(paths: Value) -> Group<Simple> {
    let config = json!({"members": [], "guards": paths, "policy": {}});
    Group {
        contract: &WORKER,
        config: serde_json::from_value(config).unwrap(),
    }
}
/// The answer to a look at the guarded coglet `id`, which is at the path `/id`.
fn looked(id: &str, revision: &str, now: &str) -> Input {
    let info = json!({"coglet": id, "path": format!("/{id}"), "revision": revision, "state": now});
    done(&format!("read:{GUARDED}{id}"), info)
}
fn pong_of(id: &str) -> Input {
    Input::Message(Message {
        from: format!("/{id}"),
        from_id: id.into(),
        kind: PONG.into(),
        body: json!({"id": BEAT}),
    })
}
/// Whom a beat asked for a sign of life.
fn pinged(effects: Vec<Effect>) -> Vec<String> {
    let pings = sent(effects).into_iter().filter(|m| m.1 == PING);
    pings.map(|m| m.0).collect()
}

#[test]
fn guards_are_one_path_or_several() {
    for (paths, expected) in [
        (json!(null), &[][..]),
        (json!("/a"), &["/a"]),
        (json!(["/a", "/b"]), &["/a", "/b"]),
    ] {
        assert_eq!(guards(paths).config.guards, expected);
    }
}

#[test]
fn every_guarded_coglet_is_repaired_by_itself() {
    let group = guards(json!(["/x", "/y"]));
    let mut state = State::default();
    let mut feed = |input| {
        let mut cx = Cx::at(SECOND);
        group.handle(&mut state, input, &mut cx).unwrap();
        cx.effects
    };
    // Nobody has to say anything first: each is asked, and is known once it answers.
    assert_eq!(pinged(feed(Input::Timer(BEAT.into()))), ["/x", "/y"]);
    for _ in 0..2 {
        for id in ["x", "y"] {
            feed(pong_of(id));
            feed(looked(id, "r1", "running"));
        }
    }
    for id in ["x", "y"] {
        feed(pong_of(id));
    }
    let mut faults = 0;
    let mut fault = |id: &str, revision: &str| {
        faults += 1;
        Input::Fault(Fault {
            coglet: id.into(),
            revision: revision.into(),
            reason: "trap".into(),
            event_id: "e".into(),
            fault_id: format!("f-{faults}"),
        })
    };
    let read = |id| vec![("coglet.read".to_owned(), json!({"coglet": id}))];
    assert_eq!(asked(&feed(fault("x", "r2"))), read("x"));
    assert_eq!(asked(&feed(fault("y", "r1"))), read("y"));
    feed(fault("x", "r2"));
    let calls = |effects: &[Effect]| -> Vec<_> {
        let calls = asked(effects).into_iter();
        calls.map(|(c, a)| (c, a["coglet"].clone())).collect()
    };
    let steps = |id: &str, names: &[&str]| -> Vec<_> {
        let names = names.iter();
        names.map(|n| (format!("coglet.{n}"), json!(id))).collect()
    };
    // New code that failed twice gives way to the code that had proved itself.
    assert_eq!(
        calls(&feed(looked("x", "r2", "faulted"))),
        steps("x", &["set_code", "redeliver", "start"])
    );
    assert_eq!(
        calls(&feed(looked("y", "r1", "faulted"))),
        steps("y", &["redeliver", "start"])
    );
    // One that is no longer to be guarded is left alone.
    assert_eq!(asked(&feed(fault("z", "r1"))), read("z"));
    assert!(asked(&feed(looked("z", "r1", "faulted"))).is_empty());
    assert_eq!(state.guarded.keys().collect::<Vec<_>>(), ["x", "y"]);
}

#[test]
fn a_coglet_that_cannot_be_read_is_forgotten_and_found_again_at_its_path() {
    let group = guards(json!(["/x"]));
    let mut state = State::default();
    let mut now = SECOND;
    let mut feed = |state: &mut State, input| {
        now += SECOND;
        let mut cx = Cx::at(now);
        group.handle(state, input, &mut cx).unwrap();
        cx.effects
    };
    let lost = |id: &str, code: &str| Input::Outcome {
        tag: tag("read", &format!("{GUARDED}{id}"), ""),
        result: Err(Failure {
            code: code.into(),
            message: String::new(),
            retryable: false,
        }),
    };
    // The late fault of a former member, which this group may no longer read.
    for code in ["not_found", "permission_denied"] {
        feed(
            &mut state,
            Input::Fault(Fault {
                coglet: "old".into(),
                revision: "r1".into(),
                reason: "trap".into(),
                event_id: "e".into(),
                fault_id: code.into(),
            }),
        );
        assert_eq!(state.guarded.len(), 1);
        feed(&mut state, lost("old", code));
        assert!(state.guarded.is_empty(), "{code}");
    }

    // What answers before it was read proves no code.
    for _ in 0..3 {
        feed(&mut state, pong_of("x"));
    }
    assert_eq!(state.guarded["x"].good, None);
    feed(&mut state, looked("x", "r1", "running"));
    // Somebody else may own it for a while.
    feed(&mut state, lost("x", "permission_denied"));
    assert_eq!(state.guarded["x"].status, Status::GivenUp);
    // A host may say the same of one that is gone, so another one is looked for.
    let beat = || Input::Timer(BEAT.into());
    assert_eq!(pinged(feed(&mut state, beat())), ["/x"]);
    feed(&mut state, lost("x", "not_found"));
    assert!(state.guarded.is_empty());
    assert_eq!(pinged(feed(&mut state, beat())), ["/x"]);
}

#[test]
fn a_guarded_coglet_that_somebody_stopped_is_not_asked_anything() {
    let group = guards(json!(["/x"]));
    let mut state = State::default();
    let beat = |state: &mut State, now: &str| {
        let mut cx = Cx::at(state.next_beat.max(SECOND));
        let at = cx.now;
        group
            .handle(state, Input::Timer(BEAT.into()), &mut cx)
            .unwrap();
        let asked = pinged(cx.effects);
        let mut cx = Cx::at(at);
        group
            .handle(state, looked("x", "r1", now), &mut cx)
            .unwrap();
        (asked, state.next_beat - at)
    };
    group
        .handle(&mut state, pong_of("x"), &mut Cx::at(1))
        .unwrap();
    beat(&mut state, "stopped");
    let rarely = 600 * SECOND;
    for _ in 0..4 {
        assert_eq!(beat(&mut state, "stopped"), (vec![], rarely));
    }
    // It is looked at all the same, so a start is noticed.
    beat(&mut state, "running");
    assert_eq!(beat(&mut state, "running").0, ["/x"]);
}

#[test]
fn the_one_guarded_coglet_of_an_older_group_stays_guarded() {
    let group = guards(json!(["/x", "/y"]));
    let mut old = json!(State::default());
    old.as_object_mut().unwrap().remove("guarded");
    let member = Member {
        status: Status::Up,
        coglet: "x".into(),
        path: "/x".into(),
        good: Some("r1".into()),
        ..Member::default()
    };
    let mut member = json!(member);
    member.as_object_mut().unwrap().remove("stopped");
    old["members"][GUARDED] = member;
    let mut state: State = serde_json::from_value(old).unwrap();
    let mut cx = Cx::at(SECOND);
    group
        .handle(&mut state, Input::Timer("other".into()), &mut cx)
        .unwrap();
    assert!(asked(&cx.effects).is_empty(), "it is not stopped");
    assert!(state.members.is_empty());
    assert_eq!(state.guarded["x"].good.as_deref(), Some("r1"));
}
