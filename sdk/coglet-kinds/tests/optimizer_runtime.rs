//! Optimizer, its child and a judge as Wasm in the Coglet runtime.
mod host;
use host::{Code, Host, build, worker_wasm};
use serde_json::{Value, json};
use std::sync::OnceLock;

fn optimizer_wasm() -> &'static [u8] {
    static WASM: OnceLock<Vec<u8>> = OnceLock::new();
    WASM.get_or_init(|| build("coglet-optimizer"))
}
fn group_wasm() -> &'static [u8] {
    static WASM: OnceLock<Vec<u8>> = OnceLock::new();
    WASM.get_or_init(|| build("coglet-group"))
}

const LANE: &str = "/lane";

fn code(wasm: &'static [u8], contract: &str, file: &str, content: Value) -> Code {
    let contract = json!({"contract": contract, "version": 1});
    Code {
        wasm,
        files: json!({"contract.json": contract, file: content}),
    }
}
fn worker(reply: &str, crash_on: &str) -> Code {
    let behaviour = json!({"reply": reply, "crash_on": crash_on});
    code(worker_wasm(), "worker", "worker.json", behaviour)
}
fn config(child: &str, judge: Option<&str>) -> Value {
    json!({"child": child, "judge": judge, "proposers": ["/author"], "listener": "/boss", "raise_to": "/boss",
        "policy": {"samples": 3, "before": 3, "share": 500, "slowdown": 100_000, "margin": 0, "certainty": 0}})
}
fn optimizer(child: &str, judge: Option<&str>) -> Code {
    let config = config(child, judge);
    code(optimizer_wasm(), "worker", "optimizer.json", config)
}
fn lane(codes: impl IntoIterator<Item = (&'static str, Code)>) -> (Host, String) {
    let mut host = Host::new(codes);
    let id = host.create(LANE, "o1", None);
    host.start(&id);
    (host, id)
}
fn propose(host: &mut Host, revision: &str) {
    let body = json!({"id": revision, "revision": revision});
    host.send("/author", LANE, "optimizer.propose", body);
}
fn find(host: &Host, to: &str, kind: &str, id: &str) -> Option<Value> {
    let found = |m: &&(String, String, Value)| m.0 == to && m.1 == kind && m.2["id"] == id;
    assert!(host.outside.iter().filter(found).count() < 2, "{id} twice");
    host.outside.iter().find(found).map(|m| m.2.clone())
}
fn verdict(host: &Host, revision: &str) -> Option<Value> {
    let body = find(host, "/author", "optimizer.verdict", revision)?;
    Some(body["result"]["ok"].clone())
}
/// Sends jobs one at a time and returns the answers.
fn jobs(host: &mut Host, name: &str, count: usize, spec: &str) -> Vec<Value> {
    let run = |n| {
        let id = format!("{name}{n}");
        let job = json!({"id": id, "spec": spec});
        host.send("/caller", LANE, "worker.job", job);
        host.until(|h| find(h, "/caller", "worker.done", &id).is_some());
        find(host, "/caller", "worker.done", &id).unwrap()["result"].clone()
    };
    (0..count).map(run).collect()
}
/// Sends jobs until the proposal has a verdict. No job may fail meanwhile.
fn judged(host: &mut Host, revision: &str) -> Value {
    propose(host, revision);
    for round in 0..60 {
        if let Some(v) = verdict(host, revision) {
            return v;
        }
        let answers = jobs(host, &format!("{revision}-{round}-"), 1, "job");
        assert!(answers[0]["ok"].is_object(), "{answers:?}");
    }
    panic!("no verdict: {}", host.state(LANE));
}
fn live(host: &Host) -> Value {
    host.state(LANE)["live"].clone()
}

#[test]
fn better_code_is_promoted_and_worse_code_is_not() {
    for restarts in [false, true] {
        let scores = json!({"reply": "", "crash_on": null, "scores": {"one": 500, "two": 900}});
        let mut o1 = optimizer("w1", Some("/judge"));
        o1.files["optimizer.json"]["policy"]["certainty"] = json!(3000);
        let (mut host, _) = lane([
            ("o1", o1),
            ("w1", worker("one", "never")),
            ("w2", worker("two", "never")),
            ("j1", code(worker_wasm(), "judge", "worker.json", scores)),
        ]);
        host.restarts = restarts;
        let judge = host.create("/judge", "j1", None);
        host.start(&judge);
        assert_eq!(jobs(&mut host, "a", 1, "job")[0]["ok"]["by"], "one");

        let verdict = judged(&mut host, "w2");
        assert_eq!(verdict["promoted"], true, "{verdict}");
        let mean = |side: &Value| side["score"].as_u64().unwrap() / side["count"].as_u64().unwrap();
        assert_eq!(
            (mean(&verdict["live"]), mean(&verdict["trial"])),
            (500, 900)
        );
        host.until(|h| h.state(LANE)["group"]["members"]["live"]["have"] == "w2");
        // The live coglet kept its state and got the new code.
        let before = host.state("/lane/live")["done"].as_u64().unwrap();
        let answer = &jobs(&mut host, "b", 1, "job")[0]["ok"];
        assert_eq!(
            *answer,
            json!({"by": "two", "done": before + 1, "spec": "job"})
        );

        if restarts {
            continue; // Slow, and the rest takes the same steps.
        }
        assert_eq!(judged(&mut host, "w1")["promoted"], false);
        assert_eq!(live(&host), "w2");
        assert_eq!(jobs(&mut host, "c", 5, "job")[4]["ok"]["by"], "two");
        assert!(host.faults.is_empty());
    }
}

#[test]
fn a_trial_that_crashes_costs_no_request() {
    for restarts in [false, true] {
        let (mut host, _) = lane([
            ("o1", optimizer("w1", None)),
            ("w1", worker("one", "never")),
            ("w2", worker("two", "job")),
        ]);
        host.restarts = restarts;
        jobs(&mut host, "a", 1, "job");
        let verdict = judged(&mut host, "w2");
        assert_eq!(
            (&verdict["promoted"], &verdict["reason"]),
            (&json!(false), &json!("it failed"))
        );
        assert_eq!(jobs(&mut host, "b", 5, "job")[4]["ok"]["by"], "one");
        // The trial is brought back to finish what it has, and meets the job once more.
        assert!((1..=2).contains(&host.faults.len()), "{:?}", host.faults);
        assert!(host.faults.iter().all(|(_, code)| code == "w2"));
    }
}

#[test]
fn promoted_code_that_fails_later_is_taken_back() {
    let (mut host, _) = lane([
        ("o1", optimizer("w1", None)),
        ("w1", worker("one", "never")),
        ("w2", worker("two", "late")),
    ]);
    jobs(&mut host, "a", 1, "job");
    assert_eq!(judged(&mut host, "w2")["promoted"], true);
    host.until(|h| h.state(LANE)["group"]["members"]["live"]["have"] == "w2");
    assert_eq!(jobs(&mut host, "b", 1, "late")[0]["ok"]["by"], "one");
    assert_eq!(live(&host), "w1");
    let news: Vec<_> = host
        .outside
        .iter()
        .filter(|m| m.1 == "optimizer.live")
        .collect();
    let revisions: Vec<_> = news.iter().map(|m| m.2["revision"].clone()).collect();
    assert_eq!(revisions, ["w1", "w2", "w1"]);
}

#[test]
fn code_that_a_group_takes_back_from_its_members_is_not_live() {
    let group = |member: &str| {
        let members = json!([{"name": "a", "revision": member}, {"name": "b", "revision": member}]);
        let config = json!({"members": members, "reports_to": LANE, "policy": {}});
        code(group_wasm(), "worker", "group.json", config)
    };
    let (mut host, _) = lane([
        ("o1", optimizer("g1", None)),
        ("g1", group("w1")),
        ("g2", group("w2")),
        ("w1", worker("one", "never")),
        ("w2", worker("two", "late")),
    ]);
    jobs(&mut host, "a", 4, "job");
    assert_eq!(judged(&mut host, "g2")["promoted"], true);
    host.until(|h| h.state("/lane/live")["members"]["a"]["have"] == "w2");
    // The group stays well, and only its member goes back.
    assert_eq!(jobs(&mut host, "b", 1, "late")[0]["ok"]["by"], "one");
    host.until(|h| live(h) == "g1");
    host.until(|h| h.state(LANE)["group"]["members"]["live"]["have"] == "g1");
    for name in ["a", "b"] {
        host.until(|h| h.state("/lane/live")["members"][name]["have"] == "w1");
    }
    assert!(host.faults.iter().all(|(_, revision)| revision == "w2"));
}

#[test]
fn the_optimizer_goes_back_past_all_code_with_the_same_fault() {
    let group = |member: &str, proof: u32| {
        let members = json!([{"name": "a", "revision": member}, {"name": "b", "revision": member}]);
        let config = json!({"members": members, "reports_to": LANE, "policy": {"proof": proof}});
        code(group_wasm(), "worker", "group.json", config)
    };
    let (mut host, id) = lane([
        ("o1", optimizer("g1", None)),
        ("o2", optimizer("g2", None)),
        ("o3", optimizer("g3", None)),
        ("g1", group("w1", 1)),
        ("g2", group("w2", 50)),
        ("g3", group("w2", 51)),
        ("w1", worker("one", "never")),
        ("w2", worker("two", "late")),
    ]);
    jobs(&mut host, "a", 6, "job");
    for (owner, given) in [("o2", "g2"), ("o3", "g3")] {
        host.set_code(&id, owner);
        jobs(&mut host, owner, 1, "job");
        host.until(|h| h.state(LANE)["group"]["members"]["live"]["have"] == given);
        jobs(&mut host, given, 2, "job");
    }
    for name in ["a", "b"] {
        host.until(|h| h.state("/lane/live")["members"][name]["have"] == "w2");
    }
    // The owner's last change is only another setting, and the fault was there before.
    assert_eq!(jobs(&mut host, "b", 1, "late")[0]["ok"]["by"], "one");
    host.until(|h| live(h) == "g1");
    for name in ["a", "b"] {
        host.until(|h| h.state("/lane/live")["members"][name]["have"] == "w1");
    }
}

#[test]
fn a_job_that_no_code_can_do_does_not_undo_code_that_another_member_proved() {
    let group = |member: &str| {
        let members = json!([{"name": "a", "revision": member}, {"name": "b", "revision": member}]);
        let config = json!({"members": members, "reports_to": LANE, "policy": {}});
        code(group_wasm(), "worker", "group.json", config)
    };
    let (mut host, id) = lane([
        ("o1", optimizer("g1", None)),
        ("o2", optimizer("g2", None)),
        ("g1", group("w1")),
        ("g2", group("w2")),
        ("w1", worker("one", "late")),
        ("w2", worker("two", "late")),
    ]);
    // The first free member gets a job, so `b` gets one only while `a` is busy.
    let at_once = |host: &mut Host, name: &str, specs: &[&str]| {
        for (n, spec) in specs.iter().enumerate() {
            let job = json!({"id": format!("{name}{n}"), "spec": spec});
            host.send("/caller", LANE, "worker.job", job);
        }
        for n in 0..specs.len() {
            let id = format!("{name}{n}");
            host.until(|h| find(h, "/caller", "worker.done", &id).is_some());
        }
    };
    let member = |h: &Host, name: &str| h.state("/lane/live")["members"][name].clone();
    jobs(&mut host, "first", 1, "job");
    for n in 0..30 {
        if member(&host, "b")["good"] == "w1" {
            break;
        }
        at_once(&mut host, &format!("p{n}-"), &["late", "job", "job", "job"]);
    }
    assert_eq!(member(&host, "b")["good"], "w1");
    host.set_code(&id, "o2");
    jobs(&mut host, "o2", 1, "job");
    host.until(|h| h.state(LANE)["group"]["members"]["live"]["have"] == "g2");
    jobs(&mut host, "g2", 9, "job");
    let (a, b) = (member(&host, "a"), member(&host, "b"));
    assert_eq!((&a["good"], &b["good"]), (&json!("w2"), &json!("w1")));
    assert_eq!(b["have"], "w2");
    at_once(&mut host, "poison", &["job", "late"]);
    jobs(&mut host, "after", 3, "job");
    assert_eq!(member(&host, "b")["have"], "w1");
    assert_eq!(member(&host, "a")["have"], "w2");
    assert_eq!(live(&host), "g2");
}

#[test]
fn a_proposal_can_heal_code_that_was_given_up() {
    let mut o1 = optimizer("w1", None);
    o1.files["optimizer.json"]["policy"]["recovery"] =
        json!({"failures": 0, "replacements": 0, "attempts": 9});
    let (mut host, _) = lane([
        ("o1", o1),
        ("w1", worker("one", "job")),
        ("w2", worker("two", "never")),
    ]);
    host.send(
        "/caller",
        LANE,
        "worker.job",
        json!({"id": "x", "spec": "job"}),
    );
    host.until(|h| h.outside.iter().any(|m| m.1 == "exception.raised"));
    propose(&mut host, "w2");
    // The request that was lost waits for the live coglet; new ones need not.
    assert_eq!(jobs(&mut host, "a", 3, "job")[2]["ok"]["by"], "two");
    host.until(|h| find(h, "/caller", "worker.done", "x").is_some());
    assert_eq!(verdict(&host, "w2").unwrap()["promoted"], true);
    assert_eq!(jobs(&mut host, "b", 1, "job")[0]["ok"]["by"], "two");
}

#[test]
fn only_a_named_proposer_is_heard() {
    let (mut host, _) = lane([
        ("o1", optimizer("w1", None)),
        ("w1", worker("one", "never")),
        ("w2", worker("two", "never")),
    ]);
    let body = json!({"id": "1", "revision": "w2"});
    host.send("/stranger", LANE, "optimizer.propose", body);
    host.until(|h| find(h, "/stranger", "optimizer.verdict", "1").is_some());
    let answer = find(&host, "/stranger", "optimizer.verdict", "1").unwrap();
    assert_eq!(answer["result"]["error"]["code"], "permission_denied");
    assert_eq!(jobs(&mut host, "a", 9, "job")[8]["ok"]["by"], "one");
}

#[test]
fn code_with_a_history_is_tried_in_place() {
    let aggregator = |crash_on: Value| {
        let behaviour = json!({"reply": "", "crash_on": crash_on});
        code(worker_wasm(), "aggregator", "worker.json", behaviour)
    };
    let o1 = code(
        optimizer_wasm(),
        "aggregator",
        "optimizer.json",
        config("a1", None),
    );
    let (mut host, _) = lane([
        ("o1", o1),
        ("a1", aggregator(json!("never"))),
        ("a2", aggregator(json!("nothing"))),
        ("a3", aggregator(json!(5))),
    ]);
    let ask = |host: &mut Host, id: &str| {
        host.send(
            "/caller",
            LANE,
            "aggregate.ask",
            json!({"id": id, "stream": "s"}),
        );
        host.until(|h| find(h, "/caller", "aggregate.answer", id).is_some());
        find(host, "/caller", "aggregate.answer", id).unwrap()["result"]["ok"].clone()
    };
    let item = |n: u64| json!({"id": n.to_string(), "stream": "s", "item": n});
    host.send("/source", LANE, "aggregate.item", item(4));
    propose(&mut host, "a2");
    for n in 0..20 {
        assert_eq!(
            ask(&mut host, &format!("a{n}")),
            json!({"items": 1, "content": 4})
        );
    }
    assert_eq!(verdict(&host, "a2").unwrap()["promoted"], true);
    assert_eq!(live(&host), "a2");
    propose(&mut host, "a3");
    host.until(|h| h.state(LANE)["trial"]["stage"] == "before");
    for n in 0..5 {
        ask(&mut host, &format!("b{n}"));
    }
    host.until(|h| h.state(LANE)["group"]["members"]["live"]["have"] == "a3");
    // The item kills the new code; the old code gets it again, with the window intact.
    host.send("/source", LANE, "aggregate.item", item(5));
    assert_eq!(ask(&mut host, "c"), json!({"items": 2, "content": 9}));
    assert_eq!(verdict(&host, "a3").unwrap()["promoted"], false);
    assert_eq!(live(&host), "a2");
    assert_eq!(host.faults, [("/lane/live".to_owned(), "a3".to_owned())]);
}

#[test]
fn optimizer_and_group_bring_each_other_back() {
    for restarts in [false, true] {
        let group = |member: &str| {
            let members = json!([{"name": "a", "revision": member}]);
            let config = json!({"members": members, "guards": LANE, "policy": {}});
            code(group_wasm(), "worker", "group.json", config)
        };
        let broken = |wasm, file: &str| code(wasm, "worker", file, json!("not a configuration"));
        let (mut host, lane) = lane([
            ("o1", optimizer("g1", None)),
            ("o2", broken(optimizer_wasm(), "optimizer.json")),
            ("g1", group("w1")),
            ("g2", group("w2")),
            ("g3", broken(group_wasm(), "group.json")),
            ("w1", worker("one", "never")),
            ("w2", worker("two", "never")),
        ]);
        host.restarts = restarts;
        jobs(&mut host, "a", 1, "job");
        let group = host.create("/lane/live", "g1", None);
        host.give(&lane, &group);
        let guarded = |h: &Host| {
            let guarded = &h.state("/lane/live")["guarded"];
            let first = guarded.as_object().and_then(|g| g.values().next());
            first.cloned().unwrap_or_default()
        };
        host.until(|h| guarded(h)["good"] == "o1");

        host.set_code(&lane, "o2");
        assert_eq!(jobs(&mut host, "b", 1, "job")[0]["ok"]["by"], "one");
        host.set_code(&group, "g3");
        assert_eq!(jobs(&mut host, "c", 1, "job")[0]["ok"]["by"], "one");
        let failed: Vec<_> = host.faults.iter().map(|(_, r)| r.as_str()).collect();
        assert_eq!(failed, ["o2", "o2", "g3"]);

        if restarts {
            continue; // As above.
        }
        // A trial of a whole group, next to the one that guards the optimizer.
        assert_eq!(judged(&mut host, "g2")["promoted"], true);
        host.until(|h| h.state("/lane/live/a")["done"].as_u64() > Some(0));
        host.until(|h| h.state("/lane/live")["members"]["a"]["have"] == "w2");
        assert_eq!(jobs(&mut host, "d", 1, "job")[0]["ok"]["by"], "two");
        assert_eq!(guarded(&host)["status"], "up");
    }
}

#[test]
fn optimizer_ships_with_the_manifest_the_tests_use() {
    let read = |raw: &str| {
        let mut manifest: Value = serde_json::from_str(raw).unwrap();
        manifest["id"].take();
        manifest
    };
    assert_eq!(
        read(include_str!("../../../coglets/optimizer/manifest.json")),
        read(include_str!("../../../coglets/group/manifest.json")),
    );
}
