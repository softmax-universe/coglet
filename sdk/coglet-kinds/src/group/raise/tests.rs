use super::*;
use crate::contract::WORKER;
use crate::group::{BEAT, Simple};
use crate::manage::Fault;
use crate::step::{Coglet, Effect, Input};

type Sent = Vec<(String, String, Value)>;

/// A group of two members and a guarded coglet, and the time.
struct Lane {
    group: Group<Simple>,
    state: State,
    now: u64,
}
impl Lane {
    fn new(config: Value) -> Self {
        let mut all = json!({"members": [{"name": "a", "revision": "r"}, {"name": "b", "revision": "r"}],
            "guards": "/desk", "raise_to": "/gate", "policy": {}});
        for (key, value) in config.as_object().unwrap() {
            all[key] = value.clone();
        }
        let group = Group {
            contract: &WORKER,
            config: serde_json::from_value(all).unwrap(),
        };
        let mut lane = Self {
            group,
            state: State::default(),
            now: SECOND,
        };
        for name in ["a", "b"] {
            lane.host("create", name, name, "stopped");
            lane.host("start", name, name, "running");
        }
        lane.say("desk", "/desk", crate::step::PONG, json!({"id": BEAT}));
        lane.host("read", "(guarded)desk", "desk", "running");
        lane
    }
    fn feed(&mut self, input: Input) -> Sent {
        let mut cx = Cx::at(self.now);
        if matches!(&input, Input::Message(m) if m.kind == "exception.raised") {
            // The host-attested health response is already available in this fixture.
            self.group.bind_unsent(&mut self.state, &Message {
                from: "/gate".into(), from_id: "gate".into(), kind: crate::step::PONG.into(),
                body: json!({"id":"group.raise_binding"}),
            });
        }
        self.group.handle(&mut self.state, input, &mut cx).unwrap();
        // The existing health contract answers probes before the first question.
        if cx.effects.iter().any(|e| {
            matches!(e, Effect::Send(s)
            if s.kind == crate::step::PING && s.body["id"] == "group.raise_binding")
        }) {
            self.group
                .handle(
                    &mut self.state,
                    Input::Message(Message {
                        from: "/gate".into(),
                        from_id: "gate".into(),
                        kind: crate::step::PONG.into(),
                        body: json!({"id":"group.raise_binding"}),
                    }),
                    &mut cx,
                )
                .unwrap();
        }
        let sent = cx.effects.into_iter().filter_map(|e| match e {
            Effect::Send(s) if s.kind != crate::step::PING => Some((s.to, s.kind, s.body)),
            _ => None,
        });
        let mut sent: Sent = sent.collect();
        sent.sort_by_key(|(_, kind, _)| kind == "worker.job");
        sent
    }
    /// The host has done `step` for `name`, which is the coglet with this id.
    fn host(&mut self, step: &str, name: &str, id: &str, now: &str) -> Sent {
        let info = json!({"coglet": id, "path": format!("/{id}"), "revision": "r", "state": now});
        self.feed(Input::Outcome {
            tag: super::super::host::tag(step, name, ""),
            result: Ok(info),
        })
    }
    fn say(&mut self, id: &str, path: &str, kind: &str, mut body: Value) -> Sent {
        // Members name a job as it was told to them last.
        let job = body["about"]["job"].as_str().and_then(|n| n.parse().ok());
        let request = job.and_then(|key: u64| Some((key, self.state.requests.get(&key)?)));
        if let Some((key, request)) = request.filter(|(_, r)| r.is_with(id)) {
            body["about"]["job"] = request.name(key).into();
        }
        self.feed(Input::Message(Message {
            from: path.into(),
            from_id: id.into(),
            kind: kind.into(),
            body,
        }))
    }
    fn job(&mut self, id: &str) -> Sent {
        self.say("me", "/me", "worker.job", json!({"id": id, "spec": 1}))
    }
    /// The name members know the last job by.
    fn last(&self) -> String {
        self.state.requests.keys().last().unwrap().to_string()
    }
    fn raise(&mut self, by: &str, id: &str, about: Value) -> Sent {
        let body = json!({"id": id, "about": about, "kind": "permission", "message": "may I?"});
        self.say(by, &format!("/{by}"), "exception.raised", body)
    }
    fn ask(&mut self, by: &str, id: &str, job: &str, message: &str) -> Sent {
        let body =
            json!({"id": id, "about": {"job": job}, "kind": "permission", "message": message});
        self.say(by, &format!("/{by}"), "exception.raised", body)
    }
    /// The job of a member that hangs on it goes to the other one.
    fn lose(&mut self, by: &str, job: &str) -> Sent {
        self.feed(Input::Undelivered {
            to: format!("/{by}"),
            kind: "worker.steer".into(),
            body: json!({"id": job}),
            failure: Failure {
                code: "internal".into(),
                message: String::new(),
                retryable: false,
            },
        })
    }
    fn gate(&mut self, id: &str, result: &Value) -> Sent {
        let body = json!({"id": id, "result": result});
        self.say("gate", "/gate", "exception.handled", body)
    }
    fn fail(&mut self, coglet: &str, n: u32) -> Sent {
        self.feed(Input::Fault(Fault {
            coglet: coglet.into(),
            revision: "r".into(),
            reason: "trap".into(),
            event_id: format!("e{n}"),
            fault_id: format!("f{n}"),
        }))
    }
}
fn kinds(sent: &Sent) -> Vec<(&str, &str)> {
    let kinds = sent
        .iter()
        .map(|(to, kind, _)| (to.as_str(), kind.as_str()));
    kinds.collect()
}
fn yes() -> Value {
    json!({"ok": {"do": "continue", "say": "yes", "by": "a person"}})
}

#[test]
fn an_exception_goes_up_under_the_callers_name_of_the_job_and_the_answer_comes_back() {
    let mut lane = Lane::new(json!({}));
    assert_eq!(kinds(&lane.job("fix-1")), [("/a", "worker.job")]);
    let up = lane.raise("a", "e1", json!({"job": "0"}));
    assert_eq!(kinds(&up), [("/gate", "exception.raised")]);
    let raised: crate::contract::Raised = serde_json::from_value(up[0].2.clone()).unwrap();
    assert_eq!(raised.about, crate::contract::About::Job("fix-1".into()));
    assert_eq!(raised.caller.as_deref(), Some("/me"));
    assert_eq!(raised.message, "may I?");
    // Repeating it from below changes nothing. The group repeats it by itself.
    assert_eq!(lane.raise("a", "e1", json!({"job": "0"})), []);
    lane.now += REPEAT;
    let again = lane.feed(Input::Timer(BEAT.into()));
    assert_eq!(again, up);

    // Only the one it was raised to can answer.
    let forged = json!({"id": raised.id, "result": yes()});
    assert_eq!(lane.say("b", "/b", "exception.handled", forged), []);
    let down = vec![(
        "/a".to_owned(),
        "exception.handled".to_owned(),
        json!({"id": "e1", "result": yes()}),
    )];
    assert_eq!(lane.gate(&raised.id, &yes()), down);
    assert_eq!(lane.gate(&raised.id, &yes()), [], "once");
    // One that lost the answer with its state gets it again and nobody is asked twice.
    assert_eq!(lane.raise("a", "e1", json!({"job": "0"})), down);
    let done = json!({"id": "0", "result": {"ok": 1}});
    let closed = lane.say("a", "/a", "worker.done", done);
    assert_eq!(kinds(&closed), [("/me", "worker.done")]);
    assert!(lane.state.raised.is_empty());
}

#[test]
fn a_job_that_waits_for_an_answer_blocks_nobody_and_is_not_taken_away() {
    let patience = 100 * SECOND;
    let mut lane = Lane::new(json!({"policy": {"patience_us": patience, "attempts": 1}}));
    lane.job("1");
    lane.job("2");
    assert_eq!(lane.job("3"), [], "both are busy");
    let up = lane.raise("a", "e1", json!({"job": "0"}));
    assert_eq!(
        kinds(&up),
        [("/gate", "exception.raised"), ("/a", "worker.job")]
    );
    let id = up[0].2["id"].as_str().unwrap().to_owned();
    lane.now += 5 * patience;
    let late = lane.feed(Input::Timer(BEAT.into()));
    let to_me = late.iter().filter(|m| m.0 == "/me");
    let late: Vec<_> = to_me.map(|m| m.2["id"].as_str().unwrap()).collect();
    assert_eq!(late, ["2", "3"], "these two took too long");
    lane.gate(&id, &yes());
    lane.now += patience;
    assert_eq!(lane.feed(Input::Timer(BEAT.into())), []);
    lane.now += 1;
    let late = lane.feed(Input::Timer(BEAT.into()));
    assert_eq!(late[0].2["id"], "1");
}

#[test]
fn the_answer_reaches_the_member_that_took_the_job_over() {
    let mut lane = Lane::new(json!({}));
    lane.job("1");
    let up = lane.raise("a", "e1", json!({"job": "0"}));
    let id = up[0].2["id"].as_str().unwrap().to_owned();
    // The member is lost with the job.
    lane.lose("a", "0");
    let holder = &lane.state.requests[&0].member;
    assert_eq!(holder.as_ref().unwrap().0, "b");
    // It gets stuck in the same place, and nobody is asked a second time.
    assert_eq!(lane.raise("b", "e9", json!({"job": "0"})), []);
    let down = lane.gate(&id, &yes());
    assert_eq!(kinds(&down), [("/b", "exception.handled")]);
    assert_eq!(down[0].2["id"], "e9");
    // The first one has no say in the job any more.
    let late = lane.raise("a", "e2", json!({"job": "0"}));
    assert_eq!(late[0].2["result"]["error"]["code"], "not_found");
}

#[test]
fn an_exception_about_waiting_work_is_not_answered_yet() {
    let mut lane = Lane::new(json!({}));
    lane.job("1");
    // It was taken back and nobody can have it now. The member may get it again, and
    // would give it up if it heard that the job is not its own.
    let request = lane.state.requests.get_mut(&0).unwrap();
    request.member = None;
    request.had = Some(("/a".into(), "a".into()));
    for member in lane.state.members.values_mut() {
        member.status = Status::Starting;
    }
    assert_eq!(lane.raise("a", "e1", json!({"job": "0"})), []);
    lane.state.members.get_mut("a").unwrap().status = Status::Up;
    lane.feed(Input::Timer(BEAT.into()));
    let up = lane.raise("a", "e1", json!({"job": "0"}));
    assert_eq!(kinds(&up), [("/gate", "exception.raised")]);
}

#[test]
fn an_exception_ends_with_its_cause() {
    let mut lane = Lane::new(json!({}));
    lane.job("1");
    lane.raise("a", "e1", json!({"job": "0"}));
    let done = json!({"id": "0", "result": {"ok": 1}});
    let over = lane.say("a", "/a", "worker.done", done);
    let expected = [("/me", "worker.done"), ("/gate", "exception.withdrawn")];
    assert_eq!(kinds(&over), expected);
    // The guarded coglet may raise some, too, and take them back.
    let up = lane.raise("desk", "e1", json!({"job": "mine"}));
    let about = (&up[0].2["about"]["job"], &up[0].2["caller"]);
    assert_eq!(about, (&json!("mine"), &json!("/desk")));
    let back = lane.say("desk", "/desk", "exception.withdrawn", json!({"id": "e1"}));
    assert_eq!(back[0].2["id"], up[0].2["id"]);
    // Others may not.
    assert_eq!(lane.raise("me", "e1", json!({"job": "1"})), []);
}

#[test]
fn a_member_that_was_given_up_is_raised_and_the_answer_decides() {
    let strict = json!({"policy": {"failures": 0, "replacements": 0}});
    let mut lane = Lane::new(strict);
    let up = lane.fail("a", 1);
    assert_eq!(kinds(&up), [("/gate", "exception.raised")]);
    let raised: crate::contract::Raised = serde_json::from_value(up[0].2.clone()).unwrap();
    assert_eq!(raised.about, crate::contract::About::Coglet("/a".into()));
    assert_eq!(raised.kind, crate::contract::Trouble::Fault);
    assert!(raised.message.ends_with("trap"), "{}", raised.message);
    // An answer that nobody gave yet does not count.
    let later = json!({"error": {"code": "unavailable", "message": "", "retryable": true}});
    lane.gate(&raised.id, &later);
    assert!(lane.state.raised.contains_key(&raised.id));

    let retry = json!({"ok": {"do": "retry", "by": "a person"}});
    assert_eq!(lane.gate(&raised.id, &retry), []);
    assert_eq!(lane.state.members["a"].status, Status::Starting);
    lane.host("start", "a", "a", "running");
    let again = lane.fail("a", 2);
    assert_ne!(again[0].2["id"], raised.id.as_str(), "a new trouble");
    let leave = json!({"ok": {"do": "give_up", "by": "a person"}});
    lane.gate(again[0].2["id"].as_str().unwrap(), &leave);
    lane.now += 10 * REPEAT;
    assert_eq!(lane.feed(Input::Timer(BEAT.into())), []);
    assert_eq!(lane.state.members["a"].status, Status::GivenUp);
}

#[test]
fn a_guarded_coglet_beyond_help_is_raised_until_it_is_well() {
    let mut lane = Lane::new(json!({"policy": {"failures": 0}}));
    let up = lane.fail("desk", 1);
    assert_eq!(up[0].2["about"], json!({"coglet": "/desk"}));
    // The group goes on trying. It runs again, which proves nothing yet.
    lane.feed(Input::Timer(BEAT.into()));
    lane.host("read", "(guarded)desk", "desk", "running");
    let pong = || json!({"id": BEAT});
    let one = lane.say("desk", "/desk", crate::step::PONG, pong());
    assert_eq!(one, []);
    let two = lane.say("desk", "/desk", crate::step::PONG, pong());
    assert_eq!(kinds(&two), [("/gate", "exception.withdrawn")]);
}

#[test]
fn without_anybody_above_the_asker_hears_so() {
    let mut lane = Lane::new(json!({"raise_to": null}));
    lane.job("1");
    let back = lane.raise("a", "e1", json!({"job": "0"}));
    assert_eq!(kinds(&back), [("/a", "exception.handled")]);
    assert_eq!(back[0].2["result"]["error"]["code"], "unavailable");
    assert!(lane.state.raised.is_empty());
}

#[test]
fn an_answer_is_only_for_what_was_asked() {
    let mut lane = Lane::new(json!({"policy": {"capacity": 2}}));
    lane.job("1");
    let push = lane.ask("a", "e1", "0", "push?");
    let push = push[0].2["id"].as_str().unwrap().to_owned();
    // Two questions about one job stay open side by side, however often they come.
    let merge = lane.ask("a", "e2", "0", "merge?");
    assert_eq!(kinds(&merge), [("/gate", "exception.raised")]);
    assert_eq!(lane.ask("a", "e1", "0", "push?"), []);
    assert_eq!(lane.ask("a", "e2", "0", "merge?"), []);
    assert_eq!(lane.gate(&push, &yes())[0].2["id"], "e1");
    // The same name for another question is another question.
    let delete = lane.ask("a", "e1", "0", "delete?");
    assert_eq!(kinds(&delete), [("/gate", "exception.raised")]);
    // For another job nobody could tell the answers apart.
    lane.job("2");
    let job = lane.last();
    if !lane.state.requests[&job.parse().unwrap()].is_with("a") {
        lane.lose("b", &job);
    }
    let mixed = lane.ask("a", "e1", &job, "delete?");
    let code = &mixed[0].2["result"]["error"]["code"];
    assert_eq!((mixed.len(), code), (1, &json!("invalid_argument")));
    // Nobody above has to read what is no exception.
    let odd = json!({"id": "e7", "about": {"job": "0"}, "kind": "permission"});
    let odd = lane.say("a", "/a", "exception.raised", odd);
    assert_eq!(odd[0].2["result"]["error"]["code"], "invalid_argument");

    // Another member that asks something else gets no answer to the first question.
    let mut lane = Lane::new(json!({}));
    lane.job("1");
    let push = lane.ask("a", "e1", "0", "push?");
    lane.lose("a", "0");
    let delete = lane.ask("b", "e1", "0", "delete?");
    let expected = [
        ("/gate", "exception.withdrawn"),
        ("/gate", "exception.raised"),
    ];
    assert_eq!(kinds(&delete), expected);
    assert_eq!(delete[0].2["id"], push[0].2["id"]);
    // Nor does it hear of what is answered to the one that had the job before.
    let mut lane = Lane::new(json!({}));
    lane.job("1");
    let push = lane.ask("a", "e1", "0", "push?");
    lane.lose("a", "0");
    let id = push[0].2["id"].as_str().unwrap();
    assert_eq!(lane.gate(id, &yes()), []);
    let same = lane.ask("b", "e5", "0", "push?");
    assert_eq!(kinds(&same), [("/b", "exception.handled")]);
}

#[test]
fn a_member_that_took_a_job_over_has_to_get_on_with_it() {
    let patience = 100 * SECOND;
    let mut lane = Lane::new(json!({"policy": {"patience_us": patience, "attempts": 2}}));
    lane.job("1");
    lane.raise("a", "e1", json!({"job": "0"}));
    lane.lose("a", "0");
    lane.job("2");
    assert_eq!(lane.job("3"), [], "both are busy");
    lane.now += patience + 1;
    let late = lane.feed(Input::Timer(BEAT.into()));
    assert!(
        late.iter().any(|m| m.0 == "/me" && m.2["id"] == "1"),
        "{late:?}"
    );
}

#[test]
fn an_error_from_above_decides_nothing() {
    let nobody = json!({"error": {"code": "unavailable", "message": "", "retryable": false}});
    let strict = json!({"policy": {"failures": 0, "replacements": 0}});
    let mut lane = Lane::new(strict);
    let up = lane.fail("a", 1);
    let id = up[0].2["id"].as_str().unwrap().to_owned();
    for result in [nobody.clone(), json!({"ok": {"do": "give_up"}}), json!(1)] {
        assert_eq!(lane.gate(&id, &result), []);
        lane.now += REPEAT;
        assert_eq!(lane.feed(Input::Timer(BEAT.into())), up, "{result}");
    }
    // About a job the member hears it and may ask again.
    let mut lane = Lane::new(json!({}));
    lane.job("1");
    let up = lane.raise("a", "e1", json!({"job": "0"}));
    let id = up[0].2["id"].as_str().unwrap();
    assert_eq!(
        kinds(&lane.gate(id, &nobody)),
        [("/a", "exception.handled")]
    );
    let up = lane.raise("a", "e1", json!({"job": "0"}));
    assert_eq!(kinds(&up), [("/gate", "exception.raised")]);
}

#[test]
fn an_exception_moves_when_somebody_else_is_to_get_it() {
    let mut lane = Lane::new(json!({}));
    lane.job("1");
    let up = lane.raise("a", "e1", json!({"job": "0"}));
    let id = up[0].2["id"].as_str().unwrap().to_owned();
    lane.group.config.raise_to = Some("/me".into());
    let moved = lane.feed(Input::Timer(BEAT.into()));
    let expected = [
        ("/gate", "exception.withdrawn"),
        ("/me", "exception.raised"),
    ];
    assert_eq!(kinds(&moved), expected);
    // Whoever gave the job needs no word on whose it is.
    assert_eq!(moved[1].2.get("caller"), None);
    assert_eq!(lane.gate(&id, &yes()), []);
    // A coglet that has no job cannot speak of one of the receiver.
    let forged = json!({"id": "e2", "about": {"job": "7"}, "caller": "/me",
        "kind": "question", "message": "which?"});
    let up = lane.say("b", "/b", "exception.raised", forged);
    assert_eq!(up[0].2["caller"], "/me");
    lane.say("b", "/b", "exception.withdrawn", json!({"id": "e2"}));
    lane.group.config.raise_to = None;
    let ended = lane.feed(Input::Timer(BEAT.into()));
    let expected = [("/a", "exception.handled"), ("/me", "exception.withdrawn")];
    assert_eq!(kinds(&ended), expected);
}

#[test]
fn a_guarded_coglet_is_left_alone_until_something_changes() {
    let mut lane = Lane::new(json!({"policy": {"failures": 0}}));
    let up = lane.fail("desk", 1);
    let leave = json!({"ok": {"do": "give_up", "by": "a person"}});
    lane.gate(up[0].2["id"].as_str().unwrap(), &leave);
    let starts = |lane: &mut Lane, revision: &str, now: &str| {
        let mut cx = Cx::at(lane.now);
        let info = json!({"coglet": "desk", "path": "/desk", "revision": revision, "state": now});
        let input = Input::Outcome {
            tag: super::super::host::tag("read", "(guarded)desk", ""),
            result: Ok(info),
        };
        lane.group.handle(&mut lane.state, input, &mut cx).unwrap();
        let calls = cx.effects.iter();
        calls
            .filter(|e| !matches!(e, Effect::Send(_) | Effect::Log(_)))
            .count()
    };
    assert_eq!(starts(&mut lane, "r", "faulted"), 0);
    assert_ne!(starts(&mut lane, "r2", "faulted"), 0, "other code");
    // It fails, too, and that is a new question.
    let again = lane.feed(Input::Fault(Fault {
        coglet: "desk".into(),
        revision: "r2".into(),
        reason: "worse".into(),
        event_id: "e2".into(),
        fault_id: "f2".into(),
    }));
    assert_eq!(kinds(&again), [("/gate", "exception.raised")]);
    // The group had started it before the answer came, so it runs and fails once more.
    lane.gate(again[0].2["id"].as_str().unwrap(), &leave);
    let fault = |n: u64| {
        let (event_id, fault_id) = (format!("e{n}"), format!("f{n}"));
        Input::Fault(Fault {
            coglet: "desk".into(),
            revision: "r2".into(),
            reason: "still".into(),
            event_id,
            fault_id,
        })
    };
    assert_eq!(starts(&mut lane, "r2", "running"), 0);
    assert_eq!(lane.feed(fault(3)), [], "nobody is asked again");
    assert_eq!(starts(&mut lane, "r2", "faulted"), 0);
    // Now somebody else starts it.
    let again = lane.feed(fault(4));
    assert_eq!(kinds(&again), [("/gate", "exception.raised")]);
}

/// A group whose supervisor has the member try again before it asks anybody.
fn retrying(retries: Value) -> Lane {
    let mut lane = Lane::new(json!({"policy": {"retries_us": retries}}));
    lane.job("fix-1");
    lane
}
impl Lane {
    fn trouble(&mut self, by: &str, id: &str, kind: &str, more: Value) -> Sent {
        let job = self.last();
        let mut body = json!({"id": id, "about": {"job": job}, "kind": kind, "message": "no"});
        for (key, value) in more.as_object().unwrap() {
            body[key] = value.clone();
        }
        self.say(by, &format!("/{by}"), "exception.raised", body)
    }
    fn beat(&mut self, after: u64) -> Sent {
        self.now += after;
        self.feed(Input::Timer(BEAT.into()))
    }
}
fn again(to: &str, id: &str) -> Sent {
    let result = json!({"ok": {"do": "retry", "by": "the supervisor"}});
    let body = json!({"id": id, "result": result});
    vec![(to.into(), "exception.handled".into(), body)]
}

#[test]
fn a_policy_has_a_member_try_again_before_anybody_else_hears_of_it() {
    let mut lane = retrying(json!({"stuck": [0], "outage": [300 * SECOND]}));
    assert_eq!(
        lane.trouble("a", "e1", "stuck", json!({})),
        again("/a", "e1")
    );
    // It may ask once more for the same answer, which is no new try.
    assert_eq!(
        lane.trouble("a", "e1", "stuck", json!({})),
        again("/a", "e1")
    );
    // Each kind has its own tries.
    assert_eq!(lane.trouble("a", "e2", "outage", json!({})), []);
    assert_eq!(lane.beat(299 * SECOND), []);
    assert_eq!(lane.beat(SECOND), again("/a", "e2"));
    // It is given once.
    assert_eq!(lane.beat(REPEAT), []);
    let up = lane.trouble("a", "e3", "stuck", json!({}));
    assert_eq!(kinds(&up), [("/gate", "exception.raised")]);
    // What the policy answered is not taken for the answer to the next one.
    let up = lane.trouble("a", "e4", "outage", json!({}));
    assert_eq!(kinds(&up), [("/gate", "exception.raised")]);
}

#[test]
fn a_beat_comes_when_an_answer_is_due() {
    let mut lane = retrying(json!({"outage": [150 * SECOND]}));
    lane.group.config.guards.clear();
    lane.beat(SECOND);
    for name in ["a", "b"] {
        lane.say(
            name,
            &format!("/{name}"),
            crate::step::PONG,
            json!({"id": BEAT}),
        );
    }
    let idle = lane.state.next_beat;
    lane.trouble("a", "e1", "outage", json!({}));
    assert!(idle > lane.now + 150 * SECOND);
    assert_eq!(lane.state.next_beat, lane.now + 150 * SECOND);
}

#[test]
fn a_try_waits_until_it_may_work() {
    let mut lane = retrying(json!({"limit": [SECOND, SECOND]}));
    let hour = 3600 * SECOND;
    let at = json!({"retry_at": lane.now + hour});
    assert_eq!(lane.trouble("a", "e1", "limit", at), []);
    assert_eq!(lane.beat(hour - 1), []);
    assert_eq!(lane.beat(1), again("/a", "e1"));
    // The later one counts, also of the pause and of what it says the next time.
    let mut lane = retrying(json!({"limit": [hour]}));
    let (start, at) = (lane.now, |at: u64| json!({"retry_at": at}));
    assert_eq!(lane.trouble("a", "e1", "limit", at(start + 1)), []);
    assert_eq!(lane.beat(hour - 1), []);
    assert_eq!(lane.trouble("a", "e1", "limit", at(start + 2 * hour)), []);
    assert_eq!(lane.beat(hour), []);
    assert_eq!(lane.beat(1), again("/a", "e1"));
    let mut lane = retrying(json!({"limit": [SECOND]}));
    // Nobody should wait for days without being asked.
    let at = json!({"retry_at": lane.now + 48 * hour});
    let up = lane.trouble("a", "e2", "limit", at);
    assert_eq!(kinds(&up), [("/gate", "exception.raised")]);
}

#[test]
fn a_policy_never_answers_for_a_person() {
    let mut lane = retrying(json!({"permission": [0], "access": [0]}));
    for (id, kind) in [("e1", "permission"), ("e2", "access")] {
        let up = lane.trouble("a", id, kind, json!({}));
        assert_eq!(kinds(&up), [("/gate", "exception.raised")]);
    }
}

#[test]
fn tries_are_those_of_the_job_and_not_of_the_member() {
    let mut lane = retrying(json!({"stuck": [0, 60 * SECOND]}));
    let job = lane.last();
    assert_eq!(
        lane.trouble("a", "e1", "stuck", json!({})),
        again("/a", "e1")
    );
    let moved = [("/a", "worker.cancel"), ("/b", "worker.job")];
    assert_eq!(kinds(&lane.lose("a", &job)), moved);
    // The same trouble at the next member is the second try.
    assert_eq!(lane.trouble("b", "e1", "stuck", json!({})), []);
    assert_eq!(lane.beat(60 * SECOND), again("/b", "e1"));
    let up = lane.trouble("b", "e2", "stuck", json!({}));
    assert_eq!(kinds(&up), [("/gate", "exception.raised")]);
}

#[test]
fn an_answer_that_was_put_off_needs_nobody_above_and_ends_with_its_cause() {
    let mut lane = retrying(json!({"outage": [60 * SECOND, 60 * SECOND]}));
    lane.group.config.raise_to = None;
    assert_eq!(lane.trouble("a", "e1", "outage", json!({})), []);
    assert_eq!(lane.beat(60 * SECOND), again("/a", "e1"));
    assert_eq!(lane.trouble("a", "e2", "outage", json!({})), []);
    lane.say("a", "/a", "exception.withdrawn", json!({"id": "e2"}));
    assert_eq!(lane.beat(60 * SECOND), []);
    // That one was not given, so there is one left.
    assert_eq!(lane.trouble("a", "e3", "outage", json!({})), []);
    assert_eq!(lane.beat(60 * SECOND), again("/a", "e3"));
    let refused = lane.trouble("a", "e4", "outage", json!({}));
    assert_eq!(refused[0].2["result"]["error"]["code"], "unavailable");
}

#[test]
fn a_question_that_changes_its_words_does_not_wait_longer_or_use_up_tries() {
    let mut lane = retrying(json!({"outage": [300 * SECOND, 900 * SECOND]}));
    for n in 0..5 {
        let words = json!({"message": format!("down for {n} min")});
        assert_eq!(lane.trouble("a", "e1", "outage", words), []);
        lane.now += 60 * SECOND;
    }
    assert_eq!(lane.beat(0), again("/a", "e1"));
    assert_eq!(lane.trouble("a", "e2", "outage", json!({})), []);
    assert_eq!(lane.beat(900 * SECOND), again("/a", "e2"));
}

#[test]
fn a_try_that_nobody_got_does_not_count() {
    let mut lane = retrying(json!({"stuck": [60 * SECOND]}));
    let job = lane.last();
    assert_eq!(lane.trouble("a", "e1", "stuck", json!({})), []);
    lane.lose("a", &job);
    assert_eq!(lane.beat(60 * SECOND), []);
    assert_eq!(lane.trouble("b", "e1", "stuck", json!({})), []);
    assert_eq!(lane.beat(60 * SECOND), again("/b", "e1"));
}

#[test]
fn a_member_that_takes_over_while_an_answer_is_due_gets_it() {
    let mut lane = retrying(json!({"stuck": [60 * SECOND]}));
    let job = lane.last();
    assert_eq!(lane.trouble("a", "e1", "stuck", json!({})), []);
    lane.lose("a", &job);
    lane.now += 30 * SECOND;
    assert_eq!(lane.trouble("b", "e7", "stuck", json!({})), []);
    assert_eq!(lane.beat(30 * SECOND), again("/b", "e7"));
    let up = lane.trouble("b", "e8", "stuck", json!({}));
    assert_eq!(kinds(&up), [("/gate", "exception.raised")]);
}

#[test]
fn two_questions_at_once_are_two_tries() {
    let mut lane = retrying(json!({"outage": [60 * SECOND]}));
    assert_eq!(lane.trouble("a", "e1", "outage", json!({})), []);
    let up = lane.trouble("a", "e2", "outage", json!({"message": "also"}));
    assert_eq!(kinds(&up), [("/gate", "exception.raised")]);
}

#[test]
fn a_question_that_changes_its_kind_does_not_wait_for_ever() {
    let mut lane = retrying(json!({"limit": [300 * SECOND], "outage": [300 * SECOND]}));
    for kind in ["limit", "outage", "limit", "outage", "limit"] {
        assert_eq!(lane.trouble("a", "e1", kind, json!({})), []);
        lane.now += 60 * SECOND;
    }
    assert_eq!(lane.beat(0), again("/a", "e1"));
}

#[test]
fn two_questions_that_are_said_again_keep_their_pauses() {
    let mut lane = retrying(json!({"outage": [300 * SECOND, 900 * SECOND]}));
    let words = |n: u64| json!({"message": format!("down for {n} min")});
    for n in 0..5 {
        for id in ["e1", "e2"] {
            assert_eq!(lane.trouble("a", id, "outage", words(n)), []);
            lane.now += SECOND;
        }
        lane.now += 58 * SECOND;
    }
    assert_eq!(lane.beat(0), again("/a", "e1"));
    assert_eq!(lane.beat(600 * SECOND), []);
    assert_eq!(lane.beat(SECOND), again("/a", "e2"));
}

fn panel(lane: &Lane) -> Value {
    let panel = lane.group.panel(&lane.state, lane.now).unwrap();
    let panel = serde_json::to_value(panel).unwrap();
    // Whoever sees it may not be allowed to see what was asked and why it failed.
    for secret in ["trap", "secret", "/me", "may I"] {
        assert!(!panel.to_string().contains(secret), "{panel}");
    }
    panel
}
/// The value and level of the number with this name in the panel.
fn shown(lane: &Lane, name: &str) -> (Value, Value) {
    let panel = panel(lane);
    let items = panel["sections"][0]["items"].as_array().unwrap();
    let item = items.iter().find(|i| i["name"] == name);
    let item = item.unwrap_or_else(|| panic!("no {name} in {panel}"));
    (item["value"].clone(), item["level"].clone())
}
fn rows(lane: &Lane) -> Value {
    panel(lane)["sections"][1]["rows"].clone()
}

#[test]
fn the_panel_shows_who_is_up_and_what_waits() {
    let mut lane = Lane::new(json!({"policy": {"failures": 0, "replacements": 0}}));
    lane.say(
        "me",
        "/me",
        "worker.job",
        json!({"id": "x", "spec": "secret"}),
    );
    assert_eq!(shown(&lane, "up"), (json!(2), json!("ok")));
    assert_eq!(shown(&lane, "guarded"), (json!(1), json!("ok")));
    assert_eq!(shown(&lane, "open").0, 1);
    let all_well = json!([
        ["a", "up", 1, 0, 0],
        ["b", "up", 0, 0, 0],
        ["/desk", "up", null, 0, 0]
    ]);
    assert_eq!(rows(&lane), all_well);

    lane.fail("a", 1);
    lane.fail("desk", 2);
    assert_eq!(shown(&lane, "up"), (json!(1), json!("bad")));
    assert_eq!(shown(&lane, "guarded"), (json!(0), json!("bad")));
    assert_eq!(shown(&lane, "raised").0, 2);
    assert_eq!(shown(&lane, "failures").0, 2);
    // The job went to the other member.
    let two_down = json!([
        ["a", "given up", 0, 1, 0],
        ["b", "up", 1, 0, 0],
        ["/desk", "given up", null, 1, 0]
    ]);
    assert_eq!(rows(&lane), two_down);
    lane.now += 3601 * SECOND;
    assert_eq!(shown(&lane, "failures").0, 0);
}

#[test]
fn the_panel_warns_of_a_member_that_is_not_up_yet() {
    let mut lane = Lane::new(json!({}));
    lane.state.members.get_mut("a").unwrap().status = Status::Starting;
    assert_eq!(shown(&lane, "up"), (json!(1), json!("warn")));
}

#[test]
fn the_panel_keeps_the_failures_of_a_member_that_was_replaced() {
    let mut lane = Lane::new(json!({"policy": {"failures": 1, "replacements": 1}}));
    lane.fail("a", 1);
    assert_eq!(rows(&lane)[0], json!(["a", "starting", 0, 1, 0]));
    lane.fail("a", 2);
    assert_eq!(rows(&lane)[0], json!(["a", "creating", 0, 0, 1]));
    assert_eq!(shown(&lane, "failures").0, 2);
}

#[test]
fn the_panel_shows_a_guarded_coglet_that_is_down_or_missing() {
    let mut lane = Lane::new(json!({"guards": ["/desk", "/gone"]}));
    let gone = json!(["/gone", "not found", null, null, null]);
    assert_eq!(rows(&lane)[3], gone);
    assert_eq!(shown(&lane, "guarded"), (json!(1), json!("warn")));
    assert_eq!(shown(&lane, "up"), (json!(2), json!("ok")));

    lane.group.config.guards.pop();
    lane.fail("desk", 1);
    assert_eq!(rows(&lane)[2], json!(["/desk", "starting", null, 1, 0]));
    assert_eq!(shown(&lane, "guarded"), (json!(0), json!("warn")));
    // One that somebody stopped is as it should be.
    let desk = lane.state.guarded.get_mut("desk").unwrap();
    desk.stopped = true;
    assert_eq!(rows(&lane)[2][1], "stopped");
    assert_eq!(shown(&lane, "guarded").1, "ok");
}

#[test]
fn the_panel_ignores_a_fault_of_a_coglet_that_nobody_knows() {
    let mut lane = Lane::new(json!({"policy": {"failures": 0}}));
    lane.fail("other", 1);
    assert_eq!(rows(&lane).as_array().unwrap().len(), 3);
    assert_eq!(shown(&lane, "failures").0, 0);
    assert_eq!(shown(&lane, "guarded").1, "ok");
}

#[test]
fn the_panel_does_not_alarm_once_a_person_left_it_down() {
    let mut lane = Lane::new(json!({"policy": {"failures": 0, "replacements": 0}}));
    let raised = lane.fail("a", 1);
    let id = raised[0].2["id"].as_str().unwrap().to_owned();
    assert_eq!(shown(&lane, "up").1, "bad");
    lane.gate(&id, &json!({"ok": {"do": "give_up", "by": "a person"}}));
    assert_eq!(rows(&lane)[0][1], "left down");
    assert_eq!(shown(&lane, "up"), (json!(1), json!("ok")));
}

#[test]
fn the_panel_says_that_new_code_was_refused() {
    let mut lane = Lane::new(json!({}));
    lane.group.config.members[0].revision = "r2".into();
    lane.state.rejected.insert("r2".into());
    assert_eq!(shown(&lane, "refused"), (json!(1), json!("warn")));
    let member = lane.state.members.get_mut("a").unwrap();
    (member.status, member.want) = (Status::Creating, "r2".into());
    assert_eq!(rows(&lane)[0][1], "refused");
    assert_eq!(shown(&lane, "up").1, "bad");
}

#[path = "identity_tests.rs"]
mod identity_tests;
