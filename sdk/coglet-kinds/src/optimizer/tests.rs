use super::*;
use crate::contract::{STORE, WORKER};
use crate::manage::Fault;
use crate::step::Effect;

/// An optimizer whose host does everything it asks for at once, except to
/// create the revision `missing`.
struct Sim {
    optimizer: Optimizer<Standard>,
    state: State,
    now: u64,
    faults: u64,
    /// Whether nobody answers whether it is there.
    deaf: bool,
    sent: Vec<(String, String, Value)>,
}
impl Sim {
    fn new(contract: &'static Contract, child: &str, policy: Value) -> Self {
        let config = json!({"child": child, "proposers": ["/author"], "policy": policy});
        let config = serde_json::from_value(config).unwrap();
        let mut sim = Self {
            optimizer: Optimizer { contract, config },
            state: State::default(),
            now: SECOND,
            faults: 0,
            deaf: false,
            sent: Vec::new(),
        };
        sim.feed(Input::Timer("nothing".into()));
        sim
    }
    fn feed(&mut self, input: Input) {
        let mut inputs = VecDeque::from([input]);
        while let Some(input) = inputs.pop_front() {
            self.now += 1;
            let mut cx = Cx::at(self.now);
            let state = &mut self.state;
            self.optimizer.handle(state, input, &mut cx).unwrap();
            for effect in cx.effects {
                match effect {
                    Effect::Send(s) => {
                        if s.kind == PING && !self.deaf {
                            inputs.push_back(Input::Message(Message {
                                from: s.to.clone(),
                                from_id: s.to.trim_start_matches('/').into(),
                                kind: PONG.into(),
                                body: s.body.clone(),
                            }));
                        }
                        self.sent.push((s.to, s.kind, s.body));
                    }
                    Effect::Call {
                        tag,
                        capability,
                        args,
                    } => {
                        let result = if args["revision"] == "missing" {
                            Err(Failure {
                                code: "not_found".into(),
                                message: String::new(),
                                retryable: false,
                            })
                        } else if capability == "coglet.create" {
                            let name = args["name"].as_str().unwrap();
                            Ok(json!({"coglet": name, "path": format!("/{name}"),
                                "revision": args["revision"], "state": "stopped"}))
                        } else {
                            Ok(json!({"revision": args["revision"]}))
                        };
                        inputs.push_back(Input::Outcome { tag, result });
                    }
                    Effect::Timer { .. } | Effect::Log(_) => {}
                }
            }
        }
    }
    fn message(&mut self, from: &str, kind: &str, body: Value) {
        self.feed(Input::Message(Message {
            from: from.into(),
            from_id: from.trim_start_matches('/').into(),
            kind: kind.into(),
            body,
        }));
    }
    fn propose(&mut self, revision: &str) {
        let body = json!({"id": revision, "revision": revision});
        self.message("/author", "optimizer.propose", body);
    }
    fn ask(&mut self, id: &str) {
        let (kind, _) = self.optimizer.contract.messages[0];
        self.message("/me", kind, json!({"id": id}));
    }
    /// The member answers the request it got last.
    fn answer(&mut self, member: &str) {
        let last = self.sent.iter().rev().find(|m| m.0 == member).unwrap();
        let id = last.2["id"].clone();
        let (kind, _) = self.optimizer.contract.failed(
            "",
            Failure {
                code: String::new(),
                message: String::new(),
                retryable: false,
            },
        );
        self.message(member, kind, json!({"id": id, "result": {"ok": 1}}));
    }
    fn fault(&mut self, coglet: &str, revision: &str, event: &str) {
        self.faults += 1;
        self.feed(Input::Fault(Fault {
            coglet: coglet.into(),
            revision: revision.into(),
            reason: "trap".into(),
            event_id: event.into(),
            fault_id: self.faults.to_string(),
        }));
    }
    fn count(&self, to: &str) -> usize {
        self.sent.iter().filter(|m| m.0 == to).count()
    }
    /// Whether each proposal was promoted, in the order of the verdicts.
    fn verdicts(&self) -> Vec<(&str, bool)> {
        let verdicts = self.sent.iter().filter(|m| m.1 == "optimizer.verdict");
        verdicts
            .map(|m| {
                let promoted = m.2["result"]["ok"]["promoted"].as_bool().unwrap();
                (m.2["id"].as_str().unwrap(), promoted)
            })
            .collect()
    }
}

#[test]
fn new_code_from_the_owner_lets_a_trial_finish_its_requests() {
    let mut sim = Sim::new(&WORKER, "w1", json!({"share": 1000}));
    sim.propose("w2");
    sim.propose("w3");
    let beside = sim.state.trial.as_ref().unwrap().beside.clone().unwrap();
    let trial = format!("/{beside}");
    sim.ask("1");
    let id = sim.sent.iter().find(|m| m.0 == trial).unwrap().2["id"].clone();
    sim.message(&trial, "worker.progress", json!({"id": id, "update": {}}));
    sim.optimizer.config.child = "w4".into();
    sim.feed(Input::Timer("nothing".into()));
    assert_eq!(sim.verdicts(), [("w2", false)]);
    assert_eq!(sim.state.live, "w4");
    // It keeps its request, gets no other, and nobody else does the same work.
    let given = sim.count(&trial);
    let live = sim.count("/live");
    sim.ask("2");
    assert_eq!((sim.count(&trial), sim.count("/live")), (given, live + 1));
    sim.answer(&trial);
    let me = |m: &&(String, String, Value)| m.1 == "worker.done" && m.2["id"] == "1";
    assert_eq!(sim.sent.iter().filter(me).count(), 1);
    assert!(!sim.state.group.members.contains_key(&beside));
    let next = sim.state.trial.as_ref().unwrap();
    assert_eq!(next.proposed.revision, "w3");
}

#[test]
fn a_rejected_trial_gives_back_what_it_has_not_begun() {
    for (contract, given_back) in [(&WORKER, true), (&JUDGE, false)] {
        let policy = json!({"share": 1000, "samples": 1, "timeout_us": 100 * SECOND,
            "recovery": {"capacity": 9}});
        let mut sim = Sim::new(contract, "w1", policy);
        sim.propose("w2");
        sim.propose("w3");
        let trial = sim.state.trial.as_ref().unwrap().beside.clone().unwrap();
        for id in ["1", "2", "3"] {
            sim.ask(id);
        }
        assert_eq!(sim.count("/live"), 0);
        sim.now += 101 * SECOND;
        sim.feed(Input::Timer("nothing".into()));
        assert_eq!(sim.verdicts(), [("w2", false)]);
        assert_eq!(sim.count("/live"), if given_back { 3 } else { 0 });
        // The next trial need not wait for them.
        sim.feed(Input::Timer("nothing".into()));
        let next = sim.state.trial.as_ref().unwrap();
        assert_eq!(next.beside.as_ref() != Some(&trial), given_back);
        let to_trial = |m: &&(String, String, Value)| m.0 == format!("/{trial}");
        let left = sim.sent.iter().filter(to_trial);
        let left = left.filter(|m| m.1 == "worker.cancel" && m.2["moved"] == true);
        assert_eq!(left.count(), if given_back { 3 } else { 0 });
    }
}

fn not_kept(since: u64) -> Value {
    json!({"member": "w0", "code": "r2", "reason": "trap", "since": since})
}

#[test]
fn code_that_the_child_does_not_keep_is_taken_back() {
    let mut sim = Sim::new(&WORKER, "w1", json!({"share": 1000}));
    // There is nothing before the first code, and strangers have no say.
    sim.message("/live", NOT_KEPT, not_kept(sim.now));
    assert_eq!(sim.state.live, "w1");
    let first = sim.now;
    for child in ["w2", "w3"] {
        sim.optimizer.config.child = child.into();
        sim.message("/other", NOT_KEPT, not_kept(sim.now + 9));
        assert_eq!(sim.state.live, child);
    }
    // It comes late and is about older code.
    sim.message("/live", NOT_KEPT, not_kept(first));
    assert_eq!(sim.state.live, "w3");
    // The code before may have the same fault, and says so itself.
    for back in ["w2", "w1", "w1"] {
        sim.message("/live", NOT_KEPT, not_kept(sim.now + 9));
        assert_eq!(sim.state.live, back);
        assert_eq!(sim.state.group.members[LIVE].have, back);
    }
    // On trial it is a failure like any other.
    sim.propose("w4");
    let trial = sim.state.trial.as_ref().unwrap().beside.clone().unwrap();
    sim.message(&format!("/{trial}"), NOT_KEPT, not_kept(sim.now));
    assert_eq!(sim.verdicts(), [("w4", false)]);
    assert_eq!(sim.state.live, "w1");
}

#[test]
fn nothing_goes_back_to_code_that_failed() {
    let mut sim = Sim::new(&WORKER, "w1", json!({"recovery": {"attempts": 1}}));
    sim.ask("1");
    sim.answer("/live");
    sim.optimizer.config.child = "w2".into();
    sim.feed(Input::Timer("nothing".into()));
    for n in 0..9 {
        if sim.state.live == "w2" {
            sim.fault("live", "w2", &format!("e{n}"));
        }
    }
    assert_eq!(sim.state.live, "w1");
    sim.message("/live", NOT_KEPT, not_kept(sim.now + 9));
    assert_eq!(sim.state.live, "w1");
}

#[test]
fn a_rejected_trial_keeps_its_jobs_while_nobody_else_runs() {
    let policy = json!({"samples": 9, "timeout_us": 100 * SECOND,
        "recovery": {"attempts": 9, "failures": 0, "replacements": 0}});
    let mut sim = Sim::new(&WORKER, "w1", policy);
    sim.fault("live", "w1", "e");
    assert_eq!(sim.state.group.members[LIVE].status, Status::GivenUp);
    sim.propose("w2");
    let trial = sim.state.trial.as_ref().unwrap().beside.clone().unwrap();
    let trial = format!("/{trial}");
    sim.ask("1");
    assert_eq!(sim.count(&trial), 1);
    sim.now += 101 * SECOND;
    sim.feed(Input::Timer("nothing".into()));
    assert_eq!(sim.verdicts(), [("w2", false)]);
    let to_trial = |m: &&(String, String, Value)| m.0 == trial && m.1 == "worker.cancel";
    assert_eq!(sim.sent.iter().filter(to_trial).count(), 0);
    sim.answer(&trial);
    let me = |m: &&(String, String, Value)| m.0 == "/me" && m.1 == "worker.done";
    assert_eq!(sim.sent.iter().filter(me).count(), 1);
}

#[test]
fn without_other_code_even_a_failed_trial_is_live() {
    let policy = json!({"samples": 1, "recovery": {"attempts": 1}});
    let mut sim = Sim::new(&STORE, "missing", policy);
    sim.propose("s2");
    sim.ask("1");
    sim.feed(Input::Timer("look:live".into()));
    sim.fault("live", "s2", "e");
    sim.fault("live", "s2", "e");
    assert_eq!(sim.verdicts(), [("s2", false)]);
    // The next trial is compared with what really runs.
    assert_eq!(sim.state.live, "s2");
    assert_eq!(sim.state.group.members[LIVE].have, "s2");
}

#[test]
fn a_late_score_does_not_count_for_the_next_trial() {
    let mut sim = Sim::new(&WORKER, "w1", json!({"share": 1000}));
    sim.optimizer.config.judge = Some("/judge".into());
    sim.propose("w2");
    sim.propose("w3");
    let trial = format!(
        "/{}",
        sim.state.trial.as_ref().unwrap().beside.as_ref().unwrap()
    );
    sim.ask("1");
    sim.answer(&trial);
    let evidence = sim.sent.iter().find(|m| m.0 == "/judge").unwrap().2.clone();
    sim.optimizer.config.child = "w4".into();
    sim.feed(Input::Timer("nothing".into()));
    let score = json!({"id": evidence["id"], "result": {"ok": {"score": 9, "reason": ""}}});
    sim.message("/judge", "judge.score", score);
    assert_eq!(sim.verdicts(), [("w2", false)]);
    let trial = sim.state.trial.as_ref().unwrap();
    assert_eq!(trial.proposed.revision, "w3");
    assert_eq!((trial.live.count, trial.trial.count), (0, 0));
}

#[test]
fn a_rollback_to_the_code_on_trial_ends_the_trial() {
    let mut sim = Sim::new(&WORKER, "w1", json!({"share": 0}));
    sim.ask("1");
    sim.answer("/live");
    sim.optimizer.config.child = "w2".into();
    sim.propose("w1");
    sim.ask("2");
    sim.fault("live", "w2", "e");
    sim.fault("live", "w2", "e");
    assert_eq!(sim.state.live, "w1");
    assert_eq!(sim.verdicts(), [("w1", true)]);
    assert!(sim.state.trial.is_none());
}

#[test]
fn code_that_did_well_on_trial_outlives_a_chance_failure() {
    let mut sim = Sim::new(&WORKER, "w1", json!({"samples": 1, "margin": -2000}));
    sim.ask("1");
    sim.answer("/live");
    sim.propose("w2");
    for n in 2..200 {
        sim.ask(&n.to_string());
        let member = sim.sent.last().unwrap().0.clone();
        sim.answer(&member);
        if !sim.verdicts().is_empty() {
            break;
        }
    }
    assert_eq!(sim.verdicts(), [("w2", true)]);
    assert_eq!(sim.state.group.members[LIVE].good.as_deref(), Some("w1"));
    sim.fault("live", "w2", "e");
    assert_eq!(sim.state.live, "w2");
    // The same event again is no chance.
    sim.fault("live", "w2", "e");
    assert_eq!(sim.state.live, "w1");
}

#[test]
fn a_trial_in_place_is_not_blamed_for_the_code_before_it() {
    let policy = json!({"samples": 2, "before": 2, "recovery": {"attempts": 1}});
    let mut sim = Sim::new(&STORE, "s1", policy);
    sim.propose("s2");
    sim.ask("1");
    sim.answer("/live");
    // The old code loses a request, which completes its measurement.
    sim.ask("2");
    sim.fault("live", "s1", "e");
    sim.fault("live", "s1", "e");
    assert_eq!(sim.state.trial.as_ref().unwrap().stage, Stage::Trying);
    assert_eq!(sim.state.group.members[LIVE].have, "s2");
    sim.ask("3");
    assert!(sim.verdicts().is_empty());
    sim.fault("live", "s2", "f");
    assert_eq!(sim.verdicts(), [("s2", false)]);
    assert_eq!(sim.state.group.members[LIVE].have, "s1");
}

#[test]
fn a_trial_in_place_that_ends_leaves_no_request_behind() {
    let mut sim = Sim::new(
        &STORE,
        "s1",
        json!({"samples": 1, "before": 1, "timeout_us": 100 * SECOND}),
    );
    sim.propose("s2");
    sim.ask("1");
    sim.answer("/live");
    sim.ask("2");
    let before = sim.count("/live");
    sim.now += 101 * SECOND;
    sim.feed(Input::Timer("nothing".into()));
    assert_eq!(sim.verdicts(), [("s2", false)]);
    // The old code gets the request the new code did not answer.
    assert_eq!(sim.count("/live"), before + 1);
    assert_eq!(sim.count("/me"), 1);
    sim.answer("/live");
    assert_eq!(sim.count("/me"), 2);
}

#[test]
fn a_trial_does_not_use_up_the_only_attempt() {
    let mut sim = Sim::new(
        &WORKER,
        "w1",
        json!({"share": 1000, "recovery": {"attempts": 1}}),
    );
    sim.propose("w2");
    let trial = sim.state.trial.as_ref().unwrap().beside.clone().unwrap();
    sim.ask("1");
    assert_eq!(sim.count(&format!("/{trial}")), 1);
    sim.fault(&trial, "w2", "e");
    assert_eq!(sim.verdicts(), [("w2", false)]);
    assert_eq!((sim.count("/live"), sim.count("/me")), (1, 0));
}

#[test]
fn a_trial_that_fails_goes_on_with_what_it_works_on() {
    let recovery = json!({"share": 1000, "recovery": {"capacity": 2}});
    let mut sim = Sim::new(&WORKER, "w1", recovery);
    sim.propose("w2");
    let name = sim.state.trial.as_ref().unwrap().beside.clone().unwrap();
    let trial = format!("/{name}");
    sim.ask("1");
    let id = sim.sent.iter().find(|m| m.0 == trial).unwrap().2["id"].clone();
    sim.message(&trial, "worker.progress", json!({"id": id, "update": {}}));
    sim.ask("2");
    assert_eq!((sim.count(&trial), sim.count("/live")), (2, 0));
    sim.fault(&name, "w2", "e");
    assert_eq!(sim.verdicts(), [("w2", false)]);
    // Only what it has said nothing about goes to the live code.
    let live = sim
        .sent
        .iter()
        .filter(|m| m.0 == "/live" && m.1 == "worker.job");
    assert_eq!(live.count(), 1);
    assert!(sim.state.group.members.contains_key(&name));
    let done = json!({"id": id, "result": {"ok": 1}});
    sim.message(&trial, "worker.done", done);
    let done = sim.sent.iter().filter(|m| m.1 == "worker.done");
    assert_eq!(done.map(|m| m.2["id"].clone()).collect::<Vec<_>>(), ["1"]);
    assert!(!sim.state.group.members.contains_key(&name));
}

#[test]
fn what_nobody_in_a_trial_could_do_goes_to_the_live_code() {
    let recovery = json!({"share": 1000, "recovery": {"attempts": 1}});
    let mut sim = Sim::new(&WORKER, "w1", recovery);
    sim.propose("w2");
    let trial = sim.state.trial.as_ref().unwrap().beside.clone().unwrap();
    let trial = format!("/{trial}");
    let error = |code: &str| json!({"error": {"code": code, "message": "", "retryable": false}});
    for (id, code, live) in [("1", "unavailable", 1), ("2", "failed", 1)] {
        sim.ask(id);
        let last = sim.sent.iter().rev().find(|m| m.0 == trial).unwrap();
        let body = json!({"id": last.2["id"], "result": error(code)});
        sim.message(&trial, "worker.done", body);
        assert_eq!(sim.count("/live"), live);
    }
    let done = sim.sent.iter().filter(|m| m.1 == "worker.done");
    assert_eq!(done.map(|m| m.2["id"].clone()).collect::<Vec<_>>(), ["2"]);
    assert_eq!(sim.state.trial.as_ref().unwrap().trial.count, 2);
}

#[test]
fn a_request_that_gets_stuck_counts_once_as_a_failure() {
    let policy = json!({"share": 1000, "recovery": {"retries_us": {"stuck": [0]}}});
    let mut sim = Sim::new(&WORKER, "w1", policy);
    sim.optimizer.config.raise_to = Some("/above".into());
    sim.propose("w2");
    let trial = sim.state.trial.as_ref().unwrap().beside.clone().unwrap();
    let trial = format!("/{trial}");
    let count = |sim: &Sim| {
        let t = sim.state.trial.as_ref().unwrap();
        [t.live, t.trial].map(|tally| (tally.count, tally.score))
    };
    let stuck = |sim: &mut Sim, member: &str, id: &str, kind: &str| {
        let job = sim.sent.iter().rev();
        let mut job = job.filter(|m| m.0 == member && m.1 == "worker.job");
        let job = job.next().unwrap().2["id"].clone();
        let body = json!({"id": id, "about": {"job": job}, "kind": kind, "message": id});
        sim.message(member, "exception.raised", body);
    };
    sim.ask("1");
    stuck(&mut sim, &trial, "a", "question");
    assert_eq!((count(&sim), sim.count("/live")), ([(0, 0); 2], 0));
    // It has the same tries as the live code.
    stuck(&mut sim, &trial, "b", "stuck");
    assert_eq!((count(&sim), sim.count("/live")), ([(0, 0); 2], 0));
    sim.feed(Input::Timer("nothing".into()));
    // The live code gets it, and nobody is asked.
    stuck(&mut sim, &trial, "f", "stuck");
    assert_eq!((count(&sim), sim.count("/live")), ([(0, 0), (1, 0)], 1));
    let last = sim.sent.iter().rev().find(|m| m.0 == trial);
    assert_eq!(last.unwrap().1, "worker.cancel");
    // The policy has it try again before anybody has to help.
    stuck(&mut sim, "/live", "c", "stuck");
    assert_eq!(count(&sim), [(0, 0), (1, 0)]);
    stuck(&mut sim, "/live", "d", "stuck");
    stuck(&mut sim, "/live", "e", "stuck");
    assert_eq!(count(&sim), [(1, 0), (1, 0)]);
    sim.answer("/live");
    assert_eq!(count(&sim), [(1, 0), (1, 0)]);
    sim.ask("2");
    sim.answer(&trial);
    assert_eq!(count(&sim), [(1, 0), (2, 1000)]);
}

#[test]
fn a_trial_ends_also_if_the_live_code_can_take_nothing_from_it() {
    for unavailable in [false, true] {
        let policy = json!({"share": 1000, "samples": 1, "margin": 1});
        let mut sim = Sim::new(&WORKER, "missing", policy);
        sim.propose("w2");
        sim.propose("w3");
        let beside = |sim: &Sim| sim.state.trial.as_ref().unwrap().beside.clone().unwrap();
        let trial = beside(&sim);
        sim.ask("1");
        if unavailable {
            let path = format!("/{trial}");
            let last = sim.sent.iter().rev().find(|m| m.0 == path).unwrap();
            let failure = json!({"code": "unavailable", "message": "", "retryable": false});
            let body = json!({"id": last.2["id"], "result": {"error": failure}});
            sim.message(&path, "worker.done", body);
            // Nobody else can do it either.
            assert_eq!(sim.count("/me"), 1);
        } else {
            sim.fault(&trial, "w2", "event");
        }
        sim.feed(Input::Timer("nothing".into()));
        assert_eq!(sim.verdicts(), [("w2", false)]);
        assert_ne!(beside(&sim), trial, "the next one began");
    }
}

#[test]
fn a_trial_that_never_answers_holds_up_no_other() {
    let mut sim = Sim::new(&WORKER, "w1", json!({"share": 1000}));
    sim.propose("w2");
    sim.propose("w3");
    let trial = sim.state.trial.as_ref().unwrap().beside.clone().unwrap();
    sim.deaf = true;
    sim.fault(&trial, "w2", "event");
    let every = sim.optimizer.config.heartbeat_us;
    for n in 1..=PINGS {
        assert_eq!(
            sim.state.trial.as_ref().unwrap().beside.as_ref(),
            Some(&trial),
            "{n}"
        );
        sim.now += every;
        sim.feed(Input::Timer("nothing".into()));
    }
    assert_ne!(
        sim.state.trial.as_ref().unwrap().beside.as_ref(),
        Some(&trial)
    );
}

#[test]
fn a_proposal_replaces_a_child_that_does_not_exist() {
    let mut sim = Sim::new(&WORKER, "missing", json!({"samples": 1}));
    sim.propose("w2");
    sim.ask("1");
    let trial = sim.state.trial.as_ref().unwrap().beside.clone().unwrap();
    sim.answer(&format!("/{trial}"));
    assert_eq!(sim.verdicts(), [("w2", true)]);
    assert_eq!(sim.state.live, "w2");
}

/// Results that alternate between two scores and took a second each.
fn results(count: u64, scores: [u32; 2]) -> Tally {
    let mut tally = Tally::default();
    for n in 0..count {
        tally.add(scores[(n % 2) as usize], SECOND);
    }
    tally
}

#[test]
fn only_code_that_is_clearly_better_is_kept() {
    let policy = Standard::default();
    let live = results(1000, [600, 800]);
    let decide = |trial: Tally| match policy.decide(Some(&live), &trial, 0) {
        Decision::Continue => "continue",
        Decision::Promote(_) => "promote",
        Decision::Reject(_) => "reject",
    };
    // A tie is not enough, however many results there are.
    assert_eq!(decide(results(20, [600, 800])), "continue");
    assert_eq!(decide(results(500, [600, 800])), "reject");
    // A small lead takes more results than a large one, and one below the margin never
    // gets there.
    assert_eq!(decide(results(20, [650, 850])), "continue");
    assert_eq!(decide(results(300, [650, 850])), "promote");
    assert_eq!(decide(results(20, [950, 1000])), "promote");
    assert_eq!(decide(results(500, [610, 810])), "reject");
    // Code that is clearly worse does not get all of its results.
    assert_eq!(decide(results(20, [300, 500])), "reject");
    assert_eq!(decide(results(19, [1000, 1000])), "continue");
}

#[test]
fn a_few_equal_scores_are_no_certainty() {
    let policy = Standard {
        samples: 2,
        ..Standard::default()
    };
    let decide = |n| policy.decide(Some(&results(n, [500; 2])), &results(n, [700; 2]), 0);
    assert_eq!(decide(2), Decision::Continue);
    assert!(matches!(decide(30), Decision::Promote(_)));
}

#[test]
fn a_trial_that_stays_undecided_ends_with_its_time() {
    let policy = Standard::default();
    let side = results(50, [600, 800]);
    let decide = |age| policy.decide(Some(&side), &side, age);
    assert_eq!(decide(policy.timeout_us), Decision::Continue);
    assert!(matches!(decide(policy.timeout_us + 1), Decision::Reject(_)));
}

#[test]
fn a_margin_below_zero_keeps_code_that_does_no_harm() {
    let policy = Standard {
        margin: -50,
        ..Standard::default()
    };
    let live = results(1000, [1000; 2]);
    let decide = |trial: Tally| policy.decide(Some(&live), &trial, 0);
    assert_eq!(decide(results(20, [1000; 2])), Decision::Continue);
    assert!(matches!(
        decide(results(200, [1000; 2])),
        Decision::Promote(_)
    ));
    let mut slow = results(200, [1000; 2]);
    slow.time_us *= 2;
    assert!(matches!(decide(slow), Decision::Reject(_)));
}

#[test]
fn code_in_place_is_kept_if_it_does_no_harm() {
    let mut sim = Sim::new(&STORE, "s1", json!({"margin": -50}));
    sim.propose("s2");
    for n in 0..700 {
        sim.ask(&n.to_string());
        sim.answer("/live");
        if !sim.verdicts().is_empty() {
            break;
        }
    }
    assert_eq!(sim.verdicts(), [("s2", true)]);
    assert_eq!(sim.state.live, "s2");
}

#[test]
fn a_trial_ends_although_the_live_code_has_too_few_results() {
    let policy = Standard::default();
    let live = results(3, [500; 2]);
    let decide = |n| policy.decide(Some(&live), &results(n, [900; 2]), 0);
    assert_eq!(decide(499), Decision::Continue);
    assert!(matches!(decide(500), Decision::Reject(_)));
}

#[test]
fn a_trial_gets_the_results_it_needs_although_they_are_more_than_the_most() {
    let policy = Standard {
        samples: 600,
        ..Standard::default()
    };
    let live = results(600, [500; 2]);
    let decide = |n| policy.decide(Some(&live), &results(n, [900; 2]), 0);
    assert_eq!(decide(599), Decision::Continue);
    assert!(matches!(decide(600), Decision::Promote(_)));
}

#[test]
fn results_without_their_squares_are_no_certainty() {
    let old = |count, score| {
        let tally = json!({"count": count, "score": score, "time_us": count});
        serde_json::from_value::<Tally>(tally).unwrap()
    };
    let mut trial = old(19, 19 * 750);
    trial.add(750, 1);
    let decision = Standard::default().decide(Some(&old(180, 180 * 700)), &trial, 0);
    assert_eq!(decision, Decision::Continue);
}

#[test]
fn a_child_gets_the_tries_of_the_recovery() {
    let policy = json!({"recovery": {"retries_us": {"stuck": [0]}}});
    let mut sim = Sim::new(&WORKER, "w1", policy);
    sim.ask("1");
    let job = sim.sent.iter().find(|m| m.0 == "/live").unwrap().2["id"].clone();
    let body = json!({"id": "e", "about": {"job": job}, "kind": "stuck", "message": "no"});
    sim.message("/live", "exception.raised", body);
    let answer = sim.sent.last().unwrap();
    assert_eq!(
        (answer.0.as_str(), answer.1.as_str()),
        ("/live", "exception.handled")
    );
    assert_eq!(answer.2["result"]["ok"]["do"], "retry");
}

#[test]
fn the_panel_shows_the_trial_and_the_group() {
    let mut sim = Sim::new(&WORKER, "w1", json!({"share": 1000}));
    let panel = |sim: &Sim| {
        let panel = sim.optimizer.panel(&sim.state, sim.now).unwrap();
        serde_json::to_value(panel).unwrap()["sections"].clone()
    };
    let idle = panel(&sim);
    assert_eq!(idle[0]["items"][0]["value"], "no trial");
    assert_eq!(idle[1]["items"], json!([["Live", "w1"]]));
    assert_eq!(idle[2]["items"][0]["value"], 1);

    sim.propose("w2");
    sim.propose("w3");
    sim.ask("1");
    let trial = sim.state.trial.as_ref().unwrap().beside.clone().unwrap();
    sim.answer(&format!("/{trial}"));
    sim.state.trial.as_mut().unwrap().trial.time_us = 2500;
    let trying = panel(&sim);
    assert_eq!(trying[0]["items"][0]["value"], "trying new code");
    assert_eq!(trying[0]["items"][1]["value"], 1);
    let tally = &sim.state.trial.as_ref().unwrap().trial;
    let rows = json!([
        ["live", "w1", 0, null, null],
        ["trial", "w2", 1, tally.mean_score(), 2.5]
    ]);
    assert_eq!(trying[1]["rows"], rows);
    assert_eq!(trying[3]["rows"].as_array().unwrap().len(), 2);

    // Once it is decided the live code may be the new one, which the results of the old
    // one must not be shown for.
    sim.state.trial.as_mut().unwrap().stage = Stage::Draining;
    sim.state.live = "w2".into();
    let ending = panel(&sim);
    assert_eq!(ending[0]["items"][0]["value"], "ending a trial");
    assert_eq!(ending[1]["items"], json!([["Live", "w2"]]));
}

#[test]
fn the_panel_of_an_optimizer_without_working_code_is_bad() {
    let sim = Sim::new(&WORKER, "missing", json!({}));
    let panel = sim.optimizer.panel(&sim.state, sim.now).unwrap();
    let panel = serde_json::to_value(panel).unwrap();
    assert_eq!(panel["sections"][0]["items"][0]["level"], "bad");
}
