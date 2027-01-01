//! The planner with a scripted model and a made-up room.
use crate::picture_tests::{Fake, inner};
use coglet_guest_rust::{Context, Event, HostError};
use serde_json::{Value, json};

type Wake = fn(&mut Context<'_, Fake>, &[Event]) -> Result<(), HostError>;
const WAKE: Wake = crate::cogent::wake::<Fake>;
const FACE: &str = "/user/a/face";
type Asked = Vec<(String, String, Value)>;

fn fake() -> Fake {
    Fake::new(&["chat.complete", "chat.step", "router.send"])
}

fn hears(fake: &mut Fake, body: Value) -> Asked {
    let payload = json!({"sender_path": FACE, "kind": "cogent.ask",
        "payload_json": body.to_string()});
    fake.step(WAKE, "router.message", payload)
}

fn asks(fake: &mut Fake, number: u64, text: &str, tools: bool) -> Asked {
    let mut ask = json!({"text": text, "page": "A room with a ball, a cup and a crown."});
    if tools {
        ask["tools"] = true.into();
    }
    hears(fake, json!({"ask": ask, "number": number}))
}

fn model(fake: &mut Fake, asked: &Asked, message: Value) -> Asked {
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0].1, "chat.step");
    let reply = json!({"choices": [{"message": message}], "usage": {"total_tokens": 100}});
    let made = json!({"reply": reply.to_string()}).to_string();
    let outcome = json!({"status": "succeeded", "result": {"payload_json": made}});
    fake.came_back(WAKE, outcome, &asked[0].0)
}

fn calls(all: &[(&str, &str, Value)]) -> Value {
    let calls: Vec<_> = all
        .iter()
        .map(|(id, name, args)| {
            json!({"id": id, "type": "function",
                "function": {"name": name, "arguments": args.to_string()}})
        })
        .collect();
    json!({"role": "assistant", "content": null, "tool_calls": calls})
}

fn says(text: &str) -> Value {
    json!({"role": "assistant", "content": text})
}

/// What went to the face.
fn sent(asked: &Asked) -> Value {
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0].1, "router.send");
    inner(&asked[0].2, "payload_json")
}

fn ran(fake: &mut Fake, number: u64, results: &[(&str, Value)]) -> Asked {
    let results: Vec<_> = results
        .iter()
        .map(|(id, result)| json!({"id": id, "result": result}))
        .collect();
    let body = json!({"tool_result": {"results": results}, "number": number});
    hears(fake, body)
}

fn request(asked: &Asked) -> Value {
    inner(&asked[0].2, "request")
}

fn last(asked: &Asked) -> Value {
    request(asked)["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone()
}

#[test]
fn it_queries_acts_checks_again_and_fixes_what_was_left() {
    let mut f = fake();
    let first = asks(&mut f, 1, "Put the toys in the middle.", true);
    let made = request(&first);
    assert_eq!(made["tools"].as_array().unwrap().len(), 5);
    let system = made["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("planning part of a Cogent"));
    assert!(!system.contains("write each action on a line"), "{system}");
    assert!(!system.contains(crate::cogent::APP_ACTS));

    let query = model(
        &mut f,
        &first,
        calls(&[("q", "page_query", json!({"kind": "toy"}))]),
    );
    assert_eq!(
        sent(&query),
        json!({"number": 1, "tools": [{"id": "q", "name": "page_query", "args": {"kind": "toy"}}]})
    );
    let second = ran(
        &mut f,
        1,
        &[("q", json!({"total": 2, "things": ["ball", "cup"]}))],
    );
    assert_eq!(last(&second)["role"], "tool");
    assert_eq!(last(&second)["tool_call_id"], "q");
    assert!(last(&second)["content"].as_str().unwrap().contains("cup"));

    let lines = json!({"lines": ["move ball 50 80", "move moon 1 1"]});
    let act = model(&mut f, &second, calls(&[("a", "page_act", lines)]));
    assert_eq!(sent(&act)["tools"][0]["name"], "page_act");
    let third = ran(
        &mut f,
        1,
        &[("a", json!({"did": 1, "failed": ["move moon 1 1"]}))],
    );
    assert!(
        last(&third)["content"]
            .as_str()
            .unwrap()
            .contains("move moon")
    );

    let check = model(
        &mut f,
        &third,
        calls(&[("c", "page_query", json!({"kind": "toy"}))]),
    );
    assert_eq!(sent(&check)["tools"][0]["id"], "c");
    let fourth = ran(
        &mut f,
        1,
        &[("c", json!({"things": [{"id": "cup", "x": 20}]}))],
    );
    let fix = json!({"lines": ["move cup 56 80"]});
    let fixed = model(&mut f, &fourth, calls(&[("b", "page_act", fix)]));
    assert_eq!(
        sent(&fixed)["tools"][0]["args"]["lines"][0],
        "move cup 56 80"
    );
    let fifth = ran(&mut f, 1, &[("b", json!({"did": 1}))]);
    let done = model(&mut f, &fifth, says("All the toys are in the middle."));
    assert_eq!(
        sent(&done),
        json!({"say": "All the toys are in the middle.", "do": [], "number": 1})
    );

    // The next question remembers the words, not the tools.
    let next = asks(&mut f, 2, "Thanks!", true);
    let messages = request(&next)["messages"].clone();
    assert_eq!(messages[2]["content"], "All the toys are in the middle.");
    assert!(!messages.to_string().contains("tool_call_id"));
}

#[test]
fn it_stops_at_the_step_limit_and_says_so() {
    let mut f = fake();
    let mut asked = asks(&mut f, 1, "Keep looking.", true);
    for n in 1..crate::cogent::planner::MAX_STEPS {
        assert_eq!(request(&asked)["tools"].as_array().unwrap().len(), 5);
        let id = format!("c{n}");
        let call = model(&mut f, &asked, calls(&[(&id, "page_describe", json!({}))]));
        assert_eq!(sent(&call)["tools"][0]["id"], *id);
        asked = ran(&mut f, 1, &[(&id, json!({}))]);
    }
    assert!(
        last(&asked)["content"]
            .as_str()
            .unwrap()
            .contains("No more tools")
    );
    let last_request = request(&asked);
    assert!(last_request.get("tools").is_none());
    let messages = last_request["messages"].as_array().unwrap();
    assert!(
        messages
            .iter()
            .all(|m| m["role"] != "tool" && m["tool_calls"].is_null())
    );
    let results = messages[messages.len() - 2]["content"].as_str().unwrap();
    assert!(results.contains("Call c1: page_describe") && results.contains("Result of c7:"));
    let end = model(&mut f, &asked, calls(&[("x", "page_describe", json!({}))]));
    assert!(
        sent(&end)["say"]
            .as_str()
            .unwrap()
            .starts_with("I could not finish")
    );
}

#[test]
fn calls_that_come_after_the_time_or_the_tokens_are_used_up_do_not_run() {
    let act = || calls(&[("a", "page_act", json!({"lines": ["move ball 1 1"]}))]);
    for late in [true, false] {
        let mut f = fake();
        let first = asks(&mut f, 1, "Move it.", true);
        // The request went out in time, with tools.
        assert!(request(&first)["tools"].is_array());
        let end = if late {
            f.now = 100_000_000;
            model(&mut f, &first, act())
        } else {
            let reply = json!({"choices": [{"message": act()}],
                "usage": {"total_tokens": 100_000}});
            let made = json!({"reply": reply.to_string()}).to_string();
            let outcome = json!({"status": "succeeded", "result": {"payload_json": made}});
            f.came_back(WAKE, outcome, &first[0].0)
        };
        // Nothing went to the face. The model is asked once more, for its answer.
        assert_eq!(end[0].1, "chat.step", "{end:?}");
        assert!(request(&end).get("tools").is_none());
        assert!(request(&end).to_string().contains("not run: the time"));
        let done = model(&mut f, &end, says("I did not move it."));
        assert_eq!(sent(&done)["say"], "I did not move it.");
    }
}

#[test]
fn a_new_question_ends_the_plan_and_what_comes_late_for_it_is_ignored() {
    let mut f = fake();
    let first = asks(&mut f, 1, "Move everything.", true);
    let lines = json!({"lines": ["move ball 1 1"]});
    model(&mut f, &first, calls(&[("a", "page_act", lines)]));
    let stop = asks(&mut f, 2, "Stop!", true);
    let past = request(&stop)["messages"].to_string();
    assert!(past.contains("interrupted before I finished"), "{past}");
    assert!(ran(&mut f, 1, &[("a", json!({}))]).is_empty());
    assert_eq!(
        sent(&model(&mut f, &stop, says("Stopped.")))["say"],
        "Stopped."
    );
}

#[test]
fn a_tool_that_does_not_exist_is_refused_without_the_face() {
    let mut f = fake();
    let first = asks(&mut f, 1, "Open a site.", true);
    let second = model(&mut f, &first, calls(&[("o", "open_url", json!({}))]));
    assert_eq!(second[0].1, "chat.step");
    assert!(
        last(&second)["content"]
            .as_str()
            .unwrap()
            .contains("no such tool")
    );
}

#[test]
fn old_faces_and_visitors_are_answered_in_one_call() {
    let mut f = fake();
    let asked = asks(&mut f, 1, "Put the toys in the middle.", false);
    assert_eq!(asked[0].1, "chat.complete");
    assert!(!request(&asked).to_string().contains("page_query"));
    let mut visitor = Fake::new(&["chat.complete", "router.send"]);
    assert_eq!(asks(&mut visitor, 1, "Hi", true)[0].1, "chat.complete");
}

#[test]
fn without_a_model_for_steps_it_answers_as_before() {
    let failed = |code: &str| json!({"status": "failed", "error": {"code": code}});
    let mut f = fake();
    let first = asks(&mut f, 1, "Hi", true);
    let second = f.came_back(WAKE, failed("not_found"), &first[0].0);
    assert_eq!(second[0].1, "chat.complete");
    assert!(
        request(&second)
            .to_string()
            .contains("write each action on a line")
    );
    // Also when it had looked before, its words are the answer.
    let mut f = fake();
    let first = asks(&mut f, 1, "What is here?", true);
    model(&mut f, &first, calls(&[("q", "page_query", json!({}))]));
    let second = ran(&mut f, 1, &[("q", json!({}))]);
    let single = f.came_back(WAKE, failed("resource_exhausted"), &second[0].0);
    assert_eq!(single[0].1, "chat.complete");
    let made = json!({"text": "A ball and a cup."}).to_string();
    let outcome = json!({"status": "succeeded", "result": {"payload_json": made}});
    let end = f.came_back(WAKE, outcome, &single[0].0);
    assert_eq!(sent(&end)["say"], "A ball and a cup.");
    // Not after the page may have changed: then it says that it did not finish.
    let mut f = fake();
    let first = asks(&mut f, 1, "Move it.", true);
    model(
        &mut f,
        &first,
        calls(&[("a", "page_act", json!({"lines": []}))]),
    );
    let second = ran(&mut f, 1, &[("a", json!({}))]);
    let end = f.came_back(WAKE, failed("invalid"), &second[0].0);
    assert!(
        sent(&end)["say"]
            .as_str()
            .unwrap()
            .contains("Some of it may be done")
    );
}
