//! Chrome tasks through the Computer planner: argument shaping, page rendering,
//! the after-page tool fence and budgets, against a loopback provider.
use coglet_llm::computer::{Planner, browser::OPERATIONS, skills};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

fn catalog() -> Vec<Value> {
    ["overlay.card", "apps.launch"]
        .into_iter()
        .chain(OPERATIONS)
        .map(|name| json!({"name":name,"parameters":{"type":"object"}}))
        .collect()
}
fn call(name: &str, args: Value) -> Value {
    json!({"id":format!("call-{name}"),"type":"function","function":{"name":name,"arguments":args.to_string()}})
}
fn calls(calls: Vec<Value>) -> Value {
    json!({"role":"assistant","content":null,"tool_calls":calls})
}
fn say(text: &str) -> Value {
    json!({"role":"assistant","content":text})
}
type Requests = Arc<Mutex<Vec<Value>>>;
/// `reply(n, request)` answers the nth model request until `turns` are served.
fn provider(
    turns: usize,
    reply: impl Fn(usize, &Value) -> Value + Send + 'static,
) -> (Planner, Requests, std::thread::JoinHandle<()>) {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/", listener.local_addr().unwrap());
    let requests = Requests::default();
    let log = requests.clone();
    let server = std::thread::spawn(move || {
        for turn in 0..turns {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                header.push(byte[0]);
            }
            let header = String::from_utf8(header).unwrap().to_lowercase();
            let len: usize = header
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .unwrap()
                .parse()
                .unwrap();
            let mut bytes = vec![0; len];
            stream.read_exact(&mut bytes).unwrap();
            let request: Value = serde_json::from_slice(&bytes).unwrap();
            let body = json!({"choices":[{"message":reply(turn, &request)}]}).to_string();
            log.lock().unwrap().push(request);
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    let planner = Planner::with_endpoint("fixture".into(), endpoint).unwrap();
    (planner, requests, server)
}

#[test]
fn page_edit_skill_reaches_the_first_request_without_a_tool_round() {
    for (request, path) in [
        ("remove the ads", "browser/clear-page"),
        ("make this page dark", "browser/edit-page"),
        ("highlight this paragraph", "browser/annotate-page"),
    ] {
        let (planner, requests, server) = provider(1, |_, _| say("Done."));
        let started = Instant::now();
        planner
            .run("k", request, &catalog(), |_, _| panic!("no tool needed"))
            .unwrap();
        server.join().unwrap();
        let elapsed = started.elapsed();
        let requests = requests.lock().unwrap();
        let messages = requests[0]["messages"].as_array().unwrap();
        let prompt = messages
            .iter()
            .find(|m| {
                m["role"] == "system"
                    && m["content"]
                        .as_str()
                        .is_some_and(|s| s.starts_with("Current host local wall-clock time:"))
            })
            .unwrap()["content"]
            .as_str()
            .unwrap();
        let pack: Value = serde_json::from_str(skills::PACK).unwrap();
        let body = pack["records"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["path"] == path)
            .unwrap()["inline_payload"]
            .as_str()
            .unwrap();
        assert!(
            prompt.contains(&format!(
                "Skill supplied for this request (no read_skill needed): {path}"
            )),
            "{request}"
        );
        assert!(prompt.contains(body));
        eprintln!(
            "{path}: added {} UTF-8 bytes (about {} tokens at 4 bytes/token), fixture turn {:?}; no extra provider round",
            body.len(),
            body.len().div_ceil(4),
            elapsed
        );
    }
}

#[test]
fn skill_lookups_and_local_refusals_are_logged_without_skill_bodies() {
    let (planner, _, server) = provider(2, |turn, _| {
        if turn == 0 {
            calls(vec![
                call("read_skill", json!({"path":"browser/clear-page"})),
                call("read_skill", json!({"path":"browser/missing"})),
                call("find_skill", json!({"query":"remove ads"})),
                call("find_skill", json!({"query":"zzzqqq"})),
                call("chrome_edit", json!({"tab_id":7,"edits":[{"kind":"undo"}]})),
            ])
        } else {
            say("Done.")
        }
    });
    let traces = Arc::new(Mutex::new(Vec::new()));
    let saved = traces.clone();
    planner
        .with_trace(move |kind, value| saved.lock().unwrap().push((kind.to_owned(), value.clone())))
        .run("k", "remove the ads", &catalog(), |_, _| {
            panic!("refused before Chrome")
        })
        .unwrap();
    server.join().unwrap();
    let traces = traces.lock().unwrap();
    let tools: Vec<_> = traces
        .iter()
        .filter(|(kind, _)| kind == "tool")
        .map(|(_, value)| value)
        .collect();
    assert_eq!(tools[0]["result"]["path"], "browser/clear-page");
    assert_eq!(tools[0]["result"]["found"], true);
    assert_eq!(tools[1]["result"]["found"], false);
    assert_eq!(tools[2]["result"]["query"], "remove ads");
    assert_eq!(tools[2]["result"]["found"], true);
    assert_eq!(tools[3]["result"]["found"], false);
    assert!(traces.iter().any(|(kind, value)| kind == "tool_refused"
        && value["tool"] == "chrome_edit"
        && value["reason"].as_str().is_some_and(|r| !r.is_empty())));
    let encoded = serde_json::to_string(&*traces).unwrap();
    assert!(!encoded.contains("inline_payload"));
    assert!(!encoded.contains("## Done when"));
}

#[test]
fn invalid_tool_arguments_are_logged_before_returning() {
    for args in ["{", "[]", &"x".repeat(65_537)] {
        let args = args.to_owned();
        let (planner, _, server) = provider(1, move |_, _| {
            let mut tool = call("chrome_act", json!({}));
            tool["function"]["arguments"] = json!(args);
            calls(vec![tool])
        });
        let traces = Arc::new(Mutex::new(Vec::new()));
        let saved = traces.clone();
        assert!(
            planner
                .with_trace(move |kind, value| saved
                    .lock()
                    .unwrap()
                    .push((kind.to_owned(), value.clone())))
                .run("k", "go", &catalog(), |_, _| panic!("invalid call"))
                .is_err()
        );
        server.join().unwrap();
        assert!(
            traces
                .lock()
                .unwrap()
                .iter()
                .any(|(kind, value)| kind == "tool_refused" && value["tool"] == "chrome_act")
        );
    }
}

#[test]
fn a_cut_off_edit_and_a_script_call_refusal_are_logged() {
    let (planner, _, server) = provider(3, |turn, _| match turn {
        0 => {
            let mut tool = call("chrome_edit", json!({}));
            tool["function"]["arguments"] = json!("{\"tab_id\":7,");
            calls(vec![tool])
        }
        1 => calls(vec![call("chrome_code", json!({"code":"snapshot(7);"}))]),
        _ => say("Done."),
    });
    let traces = Arc::new(Mutex::new(Vec::new()));
    let saved = traces.clone();
    planner
        .with_trace(move |kind, value| saved.lock().unwrap().push((kind.to_owned(), value.clone())))
        .run("k", "remove the ads", &catalog(), |_, _| {
            panic!("refused before Chrome")
        })
        .unwrap();
    server.join().unwrap();
    let traces = traces.lock().unwrap();
    for tool in ["chrome_edit", "browser.snapshot"] {
        assert!(
            traces
                .iter()
                .any(|(kind, value)| kind == "tool_refused" && value["tool"] == tool),
            "missing {tool}: {traces:?}"
        );
    }
}

#[test]
fn unrelated_requests_and_unavailable_skills_do_not_gain_an_inline_body() {
    for capabilities in [
        vec!["browser.open"],
        coglet_llm::computer::browser::OPERATIONS.to_vec(),
    ] {
        let mut library = skills::Skills::offered(capabilities.iter().copied());
        assert!(
            !library
                .index("what time is it", None)
                .contains("Skill supplied")
        );
        if !capabilities.contains(&"browser.edit") {
            assert!(
                !library
                    .index("make this page dark", None)
                    .contains("Skill supplied")
            );
        }
    }
}

#[test]
fn measure_inline_prompt_preparation() {
    let mut library = skills::Skills::offered(OPERATIONS.iter().copied());
    for request in [
        "remove the ads",
        "make this page dark",
        "highlight this paragraph",
    ] {
        let started = Instant::now();
        for _ in 0..100 {
            std::hint::black_box(library.index(request, None));
        }
        eprintln!(
            "prompt preparation for {request:?}: {:?} mean over 100 runs",
            started.elapsed() / 100
        );
    }
}
