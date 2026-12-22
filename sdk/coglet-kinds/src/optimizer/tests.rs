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
                    Effect::Send(s) => self.sent.push((s.to, s.kind, s.body)),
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
            from_id: String::new(),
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
    assert_eq!(sim.state.live, "w1");
    assert_eq!(sim.verdicts(), [("w1", true)]);
    assert!(sim.state.trial.is_none());
}

#[test]
fn a_trial_in_place_is_not_blamed_for_the_code_before_it() {
    let policy = json!({"samples": 2, "recovery": {"attempts": 1}});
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
        json!({"samples": 1, "timeout_us": 100 * SECOND}),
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
fn a_proposal_replaces_a_child_that_does_not_exist() {
    let mut sim = Sim::new(&WORKER, "missing", json!({"samples": 1}));
    sim.propose("w2");
    sim.ask("1");
    let trial = sim.state.trial.as_ref().unwrap().beside.clone().unwrap();
    sim.answer(&format!("/{trial}"));
    assert_eq!(sim.verdicts(), [("w2", true)]);
    assert_eq!(sim.state.live, "w2");
}
