//! Two real Wasm coglets: `/a` asks `/b`, which uses a capability to answer.
use coglet_graph::{Failure, Graph, Host, Member, OUTSIDE, Reply};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

fn relay() -> Vec<u8> {
    static WASM: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    WASM.get_or_init(|| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let out = root.join("target/guests");
        let build = "rustc --locked --release --target wasm32-wasip1 --lib -p coglet-graph-relay -- -C link-arg=--max-memory=16777216";
        let status = Command::new("cargo")
            .current_dir(&root)
            .args(build.split(' '))
            .env("CARGO_TARGET_DIR", &out)
            .env("CARGO_PROFILE_RELEASE_OPT_LEVEL", "s")
            .env("CARGO_PROFILE_RELEASE_LTO", "true")
            .env("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "1")
            .env("CARGO_PROFILE_RELEASE_STRIP", "true")
            .status();
        assert!(status.unwrap().success());
        let wasm = std::fs::read(out.join("wasm32-wasip1/release/coglet_graph_relay.wasm"));
        coglet_engine::nancanon::canonicalize(&wasm.unwrap()).unwrap().0
    })
    .clone()
}

/// A relay passes a message on to `to`, or asks `ask` and sends the answer back.
fn member(path: &str, relay_to: Value, may: &[&str], knows: &[&str]) -> Member {
    let list = |items: &[&str]| items.iter().map(|s| s.to_string()).collect();
    Member {
        path: path.into(),
        wasm: relay(),
        files: BTreeMap::from([("relay.json".into(), relay_to)]),
        may: list(may),
        knows: list(knows),
        ready: false,
    }
}
fn pair(may: &[&str], knows: &[&str]) -> Graph<coglet_runtime::NativeEngine> {
    Graph::open(vec![
        member("/a", json!({"to": "/b"}), &[], &["/b", OUTSIDE]),
        member("/b", json!({"ask": "sum.add"}), may, knows),
    ])
    .unwrap()
}

struct Sums(Vec<(String, String)>, Duration);
impl Host for Sums {
    fn call(&mut self, from: &str, capability: &str, request: Value, reply: Reply) {
        self.0.push((from.into(), capability.into()));
        let wait = self.1;
        std::thread::spawn(move || {
            std::thread::sleep(wait);
            reply.send(match (request["x"].as_i64(), request["y"].as_i64()) {
                (Some(x), Some(y)) => Ok(json!(x + y)),
                _ => Err(Failure::new("invalid_argument", "two numbers, please")),
            });
        });
    }
}

#[test]
fn members_pass_messages_and_ask_the_host() {
    let mut graph = pair(&["sum.add"], &["/a"]);
    let mut host = Sums(vec![], Duration::from_millis(20));
    for (request, answer) in [
        (json!({"x": 2, "y": 40}), json!({"ok": 42})),
        (json!({"x": 2}), json!({"failed": "invalid_argument"})),
    ] {
        graph.send("/a", "ask", request).unwrap();
        let message = graph.next(&mut host, &|| true).unwrap();
        assert_eq!(
            (message.from.as_str(), message.kind.as_str()),
            ("/a", "answer")
        );
        assert_eq!(message.body, answer);
    }
    assert_eq!(host.0, vec![("/b".to_owned(), "sum.add".to_owned()); 2]);
}

#[test]
fn a_member_reaches_only_what_it_was_given() {
    let mut host = Sums(vec![], Duration::ZERO);
    let mut graph = Graph::open(vec![
        member("/a", json!({"to": "/b"}), &[], &[OUTSIDE]),
        member("/b", json!({"to": "/a"}), &[], &[]),
    ])
    .unwrap();
    graph.send("/a", "ask", json!({})).unwrap();
    let message = graph.next(&mut host, &|| true).unwrap();
    assert_eq!(message.body, json!({"failed": "permission_denied"}));
    // Without the grant the runtime refuses the step that tries it.
    let mut graph = pair(&[], &["/a"]);
    graph.send("/a", "ask", json!({"x": 1, "y": 1})).unwrap();
    assert!(
        graph
            .next(&mut host, &|| true)
            .unwrap_err()
            .starts_with("/b failed")
    );
    assert!(host.0.is_empty());
    let lost = Graph::open(vec![member("/a", json!({}), &[], &["/nobody"])]);
    assert!(lost.is_err());
}

#[test]
fn cancelling_does_not_wait_for_a_slow_call() {
    let mut graph = pair(&["sum.add"], &["/a"]);
    let mut host = Sums(vec![], Duration::from_secs(20));
    graph.send("/a", "ask", json!({"x": 1, "y": 1})).unwrap();
    let began = Instant::now();
    let active = || began.elapsed() < Duration::from_secs(2);
    assert_eq!(graph.next(&mut host, &active).unwrap_err(), "cancelled");
    assert!(began.elapsed() < Duration::from_secs(10));
    assert_eq!(host.0.len(), 1);
    // An answer to that question can't pass for one to the next.
    graph.send("/a", "ask", json!({"x": 2, "y": 2})).unwrap();
    assert!(graph.next(&mut host, &|| true).is_err());
}

/// Answers with text of the length it is asked for, or with what it is given.
struct Lengths;
impl Host for Lengths {
    fn call(&mut self, _: &str, _: &str, request: Value, reply: Reply) {
        reply.send(match request["length"].as_u64() {
            _ if request["quotes"].is_u64() => Ok(json!(
                "\"".repeat(request["quotes"].as_u64().unwrap() as usize)
            )),
            _ if request["values"].is_u64() => {
                Ok(json!(vec![1; request["values"].as_u64().unwrap() as usize]))
            }
            _ if request["objects"].is_u64() => Ok(json!(vec![
                json!({"a": 1});
                request["objects"].as_u64().unwrap()
                    as usize
            ])),
            _ if request["depth"].is_u64() => {
                Ok((0..request["depth"].as_u64().unwrap())
                    .fold(json!(1), |inner, _| json!([inner])))
            }
            Some(length) => Ok(json!("x".repeat(length as usize))),
            None => Err(Failure::new("unavailable", "")),
        });
    }
}

#[test]
fn long_work_and_too_long_text_do_not_wear_a_member_out() {
    let mut graph = pair(&["sum.add"], &["/a"]);
    let mut ask = |request: Value| {
        graph.send("/a", "ask", request).unwrap();
        graph.next(&mut Lengths, &|| true).unwrap().body
    };
    for _ in 0..24 {
        let answer = ask(json!({"length": 200_000}));
        assert_eq!(answer["ok"].as_str().unwrap().len(), 200_000);
    }
    // Too long for a call, then too long to pass on, then a failure without text.
    for (request, code) in [
        (json!({"length": 1_200_000}), "resource_exhausted"),
        (json!({"length": 300_000}), "resource_exhausted"),
        (json!({"quotes": 262_143}), "resource_exhausted"),
        (json!({"values": 250_000}), "resource_exhausted"),
        (json!({"objects": 20_000}), "resource_exhausted"),
        (json!({"depth": 126}), "resource_exhausted"),
        (json!({}), "unavailable"),
    ] {
        assert_eq!(ask(request), json!({"failed": code}));
    }
    assert_eq!(ask(json!({"length": 1})), json!({"ok": "x"}));
    // The most that fits, of each kind. Quotes need the most room.
    for request in [
        json!({"values": 49_000}),
        json!({"objects": 9_000}),
        json!({"depth": 60}),
    ] {
        assert!(ask(request)["ok"].is_array());
    }
    assert_eq!(
        ask(json!({"quotes": 249_000})),
        json!({"failed": "resource_exhausted"})
    );
    assert_eq!(ask(json!({"length": 2})), json!({"ok": "xx"}));
    assert!(graph.send("/a", "ask", json!("x".repeat(300_000))).is_err());
    assert!(graph.send("/a", &"k".repeat(300_000), json!(1)).is_err());
}

#[test]
fn a_member_that_worked_a_lot_still_gets_its_turn() {
    let mut graph = Graph::open(vec![
        member("/a", json!({"forever": "/b"}), &[], &["/b"]),
        member("/b", json!({"forever": "/a"}), &[], &["/a"]),
        member("/c", json!({"ask": "sum.add"}), &["sum.add"], &[OUTSIDE]),
    ])
    .unwrap();
    let turns = std::cell::Cell::new(0);
    let active = || {
        turns.set(turns.get() + 1);
        true
    };
    for n in 0..16 {
        if n == 15 {
            graph.send("/a", "ask", json!(1)).unwrap();
            turns.set(0);
        }
        graph.send("/c", "ask", json!({"length": 1})).unwrap();
        graph.next(&mut Lengths, &active).unwrap();
    }
    assert!(turns.get() < 15, "{} turns", turns.get());
}

#[test]
fn a_timer_fires_while_others_are_busy() {
    let mut graph = Graph::open(vec![
        member("/t", json!({"after": 300_000}), &[], &[OUTSIDE]),
        member("/a", json!({"forever": "/b"}), &[], &["/b"]),
        member("/b", json!({"forever": "/a"}), &[], &["/a"]),
    ])
    .unwrap();
    graph.send("/a", "ask", json!(1)).unwrap();
    graph.send("/t", "ask", json!(1)).unwrap();
    let began = Instant::now();
    let active = || began.elapsed() < Duration::from_secs(20);
    assert_eq!(graph.next(&mut Lengths, &active).unwrap().body, "time");
}

/// A member that is ready learned its own address as the graph opened.
#[test]
fn a_ready_member_sends_without_a_step_to_start() {
    struct Notes<'a>(&'a std::cell::Cell<u32>, u32);
    impl Host for Notes<'_> {
        fn call(&mut self, _: &str, _: &str, _: Value, reply: Reply) {
            self.1 = self.0.get();
            reply.send(Ok(json!(1)));
        }
    }
    // How often the graph looks before the first call, which is once for each step.
    let looks = |ready: bool| {
        let members = [
            member("/a", json!({"to": "/b"}), &[], &["/b", OUTSIDE]),
            member("/b", json!({"ask": "sum.add"}), &["sum.add"], &["/a"]),
        ];
        let members = members.map(|member| Member { ready, ..member });
        let mut graph = Graph::open(members.into()).unwrap();
        let turns = std::cell::Cell::new(0);
        let active = || {
            turns.set(turns.get() + 1);
            true
        };
        let mut host = Notes(&turns, 0);
        graph.send("/a", "ask", json!({})).unwrap();
        assert_eq!(
            graph.next(&mut host, &active).unwrap().body,
            json!({"ok": 1})
        );
        host.1
    };
    // Without it, `/a` and `/b` each take one more step before the call goes out.
    assert_eq!(looks(false) - looks(true), 2);
}

/// Members take turns, but one that only hears that its message arrived goes after the others.
#[test]
fn a_receipt_does_not_hold_up_the_work() {
    struct Notes<'a>(&'a std::cell::Cell<u32>, u32);
    impl Host for Notes<'_> {
        fn call(&mut self, _: &str, _: &str, _: Value, reply: Reply) {
            self.1 = self.0.get();
            reply.send(Ok(json!(1)));
        }
    }
    // After `/b` it is the turn of `/a`, which has only a receipt.
    let mut graph = Graph::open(vec![
        member("/c", json!({"ask": "sum.add"}), &["sum.add"], &["/b"]),
        member("/b", json!({"to": "/c"}), &[], &["/c", "/a"]),
        member("/a", json!({"to": "/b"}), &[], &["/b", OUTSIDE]),
    ])
    .unwrap();
    let turns = std::cell::Cell::new(0);
    let active = || {
        turns.set(turns.get() + 1);
        true
    };
    let mut host = Notes(&turns, 0);
    graph.send("/a", "ask", json!({})).unwrap();
    graph.next(&mut host, &active).unwrap();
    // Once more, because each member's first turn is for starting.
    turns.set(0);
    graph.send("/a", "ask", json!({})).unwrap();
    graph.next(&mut host, &active).unwrap();
    // With the receipts in turn it is one more.
    assert_eq!(host.1, 6);
}
