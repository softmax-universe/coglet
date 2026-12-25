//! Group and its members as Wasm in the Coglet runtime.
mod host;
use host::{Code, Host, build, worker_wasm};
use serde_json::{Value, json};
use std::sync::OnceLock;

fn group_wasm() -> &'static [u8] {
    static WASM: OnceLock<Vec<u8>> = OnceLock::new();
    WASM.get_or_init(|| build("coglet-group"))
}

const GROUP: &str = "/lane";

fn contract() -> Value {
    json!({"contract": "worker", "version": 1})
}
fn worker(reply: &str, crash_on: Value) -> Code {
    let files =
        json!({"contract.json": contract(), "worker.json": {"reply": reply, "crash_on": crash_on}});
    Code {
        wasm: worker_wasm(),
        files,
    }
}
fn group(members: &[(&str, &str)], policy: Value) -> Code {
    let members: Vec<_> = members
        .iter()
        .map(|(n, r)| json!({"name": n, "revision": r}))
        .collect();
    let config =
        json!({"members": members, "listener": "/boss", "raise_to": "/boss", "policy": policy});
    Code {
        wasm: group_wasm(),
        files: json!({"contract.json": contract(), "group.json": config}),
    }
}
fn lane(codes: impl IntoIterator<Item = (&'static str, Code)>) -> (Host, String) {
    let mut host = Host::new(codes);
    let id = host.create(GROUP, "g1", None);
    host.start(&id);
    (host, id)
}
fn job(host: &mut Host, id: &str, spec: Value) {
    host.send(
        "/caller",
        GROUP,
        "worker.job",
        json!({"id": id, "spec": spec}),
    );
}
fn answer(host: &Host, id: &str) -> Option<Value> {
    let found: Vec<_> = host
        .outside
        .iter()
        .filter(|(to, kind, body)| to == "/caller" && kind == "worker.done" && body["id"] == id)
        .collect();
    assert!(found.len() < 2, "{id} was answered twice");
    found.first().map(|(_, _, body)| body["result"].clone())
}
fn finish(host: &mut Host, ids: &[&str]) {
    host.until(|h| ids.iter().all(|id| answer(h, id).is_some()));
}

/// Same outcome when every coglet is thrown away and reopened after each step.
fn both_ways(test: impl Fn(bool)) {
    test(false);
    test(true);
}

#[test]
fn members_answer_through_the_group() {
    both_ways(|restarts| {
        let (mut host, _) = lane([
            ("g1", group(&[("a", "w1"), ("b", "w1")], json!({}))),
            ("w1", worker("one", json!("never"))),
        ]);
        host.restarts = restarts;
        for id in ["1", "x", "y", "z"] {
            job(&mut host, id, json!({"n": id}));
        }
        // Repeating an open request changes nothing.
        job(&mut host, "x", json!({"n": "x"}));
        finish(&mut host, &["1", "x", "y", "z"]);
        assert_eq!(answer(&host, "y").unwrap()["ok"]["spec"], json!({"n": "y"}));
        let done = |m: &str| {
            host.state(&format!("{GROUP}/{m}"))["done"]
                .as_u64()
                .unwrap()
        };
        assert_eq!(done("a") + done("b"), 4);
        assert!(done("a") > 0 && done("b") > 0);
    });
}

#[test]
fn a_request_that_kills_members_fails_alone() {
    both_ways(|restarts| {
        let (mut host, _) = lane([
            ("g1", group(&[("a", "w1")], json!({}))),
            ("w1", worker("one", json!("poison"))),
        ]);
        host.restarts = restarts;
        job(&mut host, "before", json!(1));
        job(&mut host, "bad", json!("poison"));
        job(&mut host, "after", json!(2));
        finish(&mut host, &["before", "bad", "after"]);
        assert_eq!(
            answer(&host, "bad").unwrap()["error"]["code"],
            "unavailable"
        );
        // Three attempts of two tries each; the member kept its state throughout.
        assert_eq!(host.faults.len(), 6);
        assert_eq!(answer(&host, "after").unwrap()["ok"]["done"], 2);
    });
}

#[test]
fn bad_code_is_rolled_back_and_the_request_survives() {
    both_ways(|restarts| {
        let (mut host, id) = lane([
            ("g1", group(&[("a", "w1")], json!({}))),
            ("g2", group(&[("a", "w2")], json!({}))),
            ("g3", group(&[("a", "w3")], json!({}))),
            ("w1", worker("one", json!("never"))),
            ("w2", worker("two", json!("job"))),
            ("w3", worker("three", json!("never"))),
        ]);
        host.restarts = restarts;
        job(&mut host, "1", json!("job"));
        finish(&mut host, &["1"]);
        host.set_code(&id, "g2");
        job(&mut host, "2", json!("job"));
        finish(&mut host, &["2"]);
        assert_eq!(
            answer(&host, "2").unwrap()["ok"],
            json!({"by": "one", "done": 2, "spec": "job"})
        );
        // Once can be chance.
        let fault = ("/lane/a".to_owned(), "w2".to_owned());
        assert_eq!(host.faults, [fault.clone(), fault]);
        // The next revision is installed on the running member.
        host.set_code(&id, "g3");
        job(&mut host, "3", json!("job"));
        host.until(|h| h.state(GROUP)["members"]["a"]["have"] == "w3");
        job(&mut host, "4", json!("job"));
        finish(&mut host, &["3", "4"]);
        assert_eq!(
            answer(&host, "4").unwrap()["ok"],
            json!({"by": "three", "done": 4, "spec": "job"})
        );
    });
}

#[test]
fn the_recovery_rules_change_on_a_running_group() {
    let strict = json!({"attempts": 1, "event_failures": 1});
    let (mut host, id) = lane([
        ("g1", group(&[("a", "w1")], json!({}))),
        ("g2", group(&[("a", "w1")], strict)),
        ("w1", worker("one", json!("poison"))),
    ]);
    job(&mut host, "1", json!("poison"));
    finish(&mut host, &["1"]);
    assert_eq!(host.faults.len(), 6);
    host.set_code(&id, "g2");
    job(&mut host, "2", json!("poison"));
    finish(&mut host, &["2"]);
    assert_eq!(host.faults.len(), 7);
}

#[test]
fn a_member_that_keeps_failing_is_replaced_then_given_up() {
    let policy = json!({"failures": 1, "event_failures": 9, "attempts": 9, "replacements": 1});
    let (mut host, id) = lane([
        ("g1", group(&[("a", "w1")], policy.clone())),
        ("g2", group(&[("a", "w2")], policy)),
        ("w1", worker("one", json!("job"))),
        ("w2", worker("two", json!("never"))),
    ]);
    job(&mut host, "1", json!("job"));
    host.until(|h| {
        h.outside
            .iter()
            .any(|(to, kind, _)| to == "/boss" && kind == "exception.raised")
    });
    let paths: Vec<_> = host.faults.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(paths, ["/lane/a", "/lane/a", "/lane/a-1", "/lane/a-1"]);
    assert!(
        answer(&host, "1").is_none(),
        "the request waits for working code"
    );
    host.set_code(&id, "g2");
    finish(&mut host, &["1"]);
    assert_eq!(answer(&host, "1").unwrap()["ok"]["by"], "two");
}

#[test]
fn code_with_another_contract_is_refused() {
    let mut store = worker("store", json!("never"));
    store.files["contract.json"] = json!({"contract": "store", "version": 1});
    let (mut host, id) = lane([
        ("g1", group(&[("a", "w1")], json!({}))),
        ("g2", group(&[("a", "s1")], json!({}))),
        ("w1", worker("one", json!("never"))),
        ("s1", store),
    ]);
    job(&mut host, "1", json!(1));
    finish(&mut host, &["1"]);
    host.set_code(&id, "g2");
    job(&mut host, "2", json!(2));
    finish(&mut host, &["2"]);
    assert_eq!(
        answer(&host, "2").unwrap()["ok"],
        json!({"by": "one", "done": 2, "spec": 2})
    );
    assert_eq!(host.state(GROUP)["rejected"], json!(["s1"]));
}

#[test]
fn a_group_can_be_a_member() {
    let (mut host, _) = lane([
        ("g1", group(&[("inner", "g2")], json!({}))),
        ("g2", group(&[("a", "w1")], json!({}))),
        ("w1", worker("one", json!("poison"))),
    ]);
    job(&mut host, "1", json!("job"));
    job(&mut host, "2", json!("poison"));
    finish(&mut host, &["1", "2"]);
    assert_eq!(
        answer(&host, "1").unwrap()["ok"],
        json!({"by": "one", "done": 1, "spec": "job"})
    );
    // The inner group dealt with it; the outer one saw an ordinary answer.
    assert_eq!(answer(&host, "2").unwrap()["error"]["code"], "unavailable");
    assert!(host.faults.iter().all(|(path, _)| path == "/lane/inner/a"));
}

#[test]
fn a_stream_stays_on_one_member() {
    let aggregator = |mut code: Code| {
        code.files["contract.json"] = json!({"contract": "aggregator", "version": 1});
        code
    };
    let (mut host, _) = lane([
        (
            "g1",
            aggregator(group(&[("a", "w1"), ("b", "w1")], json!({}))),
        ),
        ("w1", aggregator(worker("one", json!(666)))),
    ]);
    // An item that kills its member is dropped; the window around it survives.
    let items = [
        ("s0", 1),
        ("s1", 10),
        ("s2", 100),
        ("s0", 666),
        ("s0", 2),
        ("s1", 20),
        ("s0", 3),
        ("s1", 30),
    ];
    for (n, (stream, item)) in items.into_iter().enumerate() {
        let item = json!({"id": n.to_string(), "stream": stream, "item": item});
        host.send("/source", GROUP, "aggregate.item", item);
    }
    let question = json!({"id": "q", "stream": "s2"});
    host.send("/caller", GROUP, "aggregate.ask", question);
    host.until(|h| h.outside.len() == 3);
    let find = |to: &str, stream: &Value| {
        let found = |m: &&(String, String, Value)| m.0 == to && m.2["stream"] == *stream;
        host.outside.iter().find(found).unwrap().2.clone()
    };
    // Members report to the group, which reports to its listener.
    assert_eq!(
        find("/boss", &json!("s0"))["summary"],
        json!({"items": 3, "content": 6})
    );
    assert_eq!(
        find("/boss", &json!("s1"))["summary"],
        json!({"items": 3, "content": 60})
    );
    let answer = find("/caller", &Value::Null);
    assert_eq!(
        answer,
        json!({"id": "q", "result": {"ok": {"items": 1, "content": 100}}})
    );
}

#[test]
fn a_group_brings_back_every_coglet_it_guards() {
    both_ways(|restarts| {
        let guards = |paths: Value| {
            let mut code = group(&[("a", "w1")], json!({}));
            code.files["group.json"]["guards"] = paths;
            code
        };
        let (mut host, id) = lane([
            ("g1", guards(json!("/desk"))),
            ("g2", guards(json!(["/desk", "/notes"]))),
            ("w1", worker("one", json!("poison"))),
            ("w2", worker("two", json!("job"))),
        ]);
        host.restarts = restarts;
        for path in ["/desk", "/notes"] {
            let guarded = host.create(path, "w1", Some(&id));
            host.start(&guarded);
        }
        let good = |h: &Host, path: &str| {
            let guarded = h.state(GROUP)["guarded"].clone();
            let mut all = guarded.as_object().into_iter().flat_map(|g| g.values());
            all.any(|m| m["path"] == path && m["good"] == "w1")
        };
        // A Group begins when it first hears something.
        job(&mut host, "0", json!("job"));
        finish(&mut host, &["0"]);
        host.until(|h| good(h, "/desk"));
        assert!(!good(&host, "/notes"));
        host.set_code(&id, "g2");
        host.until(|h| good(h, "/notes"));

        let mut ask = |path: &str, id: &str, spec: &str| {
            let job = json!({"id": id, "spec": spec});
            host.send("/caller", path, "worker.job", job);
        };
        // An event that kills one of them is dropped, and it goes on.
        ask("/notes", "bad", "poison");
        ask("/notes", "1", "job");
        ask("/desk", "2", "job");
        finish(&mut host, &["1", "2"]);
        assert_eq!(answer(&host, "1").unwrap()["ok"]["done"], 1);
        // New code of the other that fails gives way to the code before.
        let desk = host.create("/desk", "w1", None);
        host.set_code(&desk, "w2");
        host.send(
            "/caller",
            "/desk",
            "worker.job",
            json!({"id": "3", "spec": "job"}),
        );
        finish(&mut host, &["3"]);
        let by = json!({"by": "one", "done": 2, "spec": "job"});
        assert_eq!(answer(&host, "3").unwrap()["ok"], by);
        let expected = [
            ("/notes", "w1"),
            ("/notes", "w1"),
            ("/desk", "w2"),
            ("/desk", "w2"),
        ];
        let expected = expected.map(|(path, code)| (path.to_owned(), code.to_owned()));
        assert_eq!(host.faults, expected);
    });
}
