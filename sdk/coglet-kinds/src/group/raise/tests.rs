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
        self.group.handle(&mut self.state, input, &mut cx).unwrap();
        let sent = cx.effects.into_iter().filter_map(|e| match e {
            Effect::Send(s) if s.kind != crate::step::PING => Some((s.to, s.kind, s.body)),
            _ => None,
        });
        sent.collect()
    }
    /// The host has done `step` for `name`, which is the coglet with this id.
    fn host(&mut self, step: &str, name: &str, id: &str, now: &str) -> Sent {
        let info = json!({"coglet": id, "path": format!("/{id}"), "revision": "r", "state": now});
        self.feed(Input::Outcome {
            tag: super::super::host::tag(step, name, ""),
            result: Ok(info),
        })
    }
    fn say(&mut self, id: &str, path: &str, kind: &str, body: Value) -> Sent {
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
    fn raise(&mut self, by: &str, id: &str, about: Value) -> Sent {
        let body = json!({"id": id, "about": about, "kind": "permission", "message": "may I?"});
        self.say(by, &format!("/{by}"), "exception.raised", body)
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
    let late: Vec<_> = late.iter().map(|m| m.2["id"].as_str().unwrap()).collect();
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
    lane.feed(Input::Undelivered {
        to: "/a".into(),
        kind: "worker.steer".into(),
        body: json!({"id": "0"}),
        failure: Failure {
            code: "internal".into(),
            message: String::new(),
            retryable: false,
        },
    });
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
    assert_eq!(up[0].2["about"]["job"], "mine");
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
