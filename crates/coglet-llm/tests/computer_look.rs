//! After an edit the model sees one picture of the page, unless the app refuses it (ADR-0081).
use coglet_llm::computer::{Planner, browser::look};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
};

const PICTURE: &str = "cGljdHVyZQ";

fn call(name: &str, args: Value) -> Value {
    json!({"role":"assistant","content":null,"tool_calls":[{"id":"c","type":"function",
        "function":{"name":name,"arguments":args.to_string()}}]})
}
fn say(text: &str) -> Value {
    json!({"role":"assistant","content":text})
}
fn edit(edits: Value) -> Value {
    call("chrome_edit", json!({"tab_id":7,"edits":edits}))
}
fn open() -> Value {
    call("chrome_open", json!({"url":"https://news.example/"}))
}
fn page(nodes: Value) -> Value {
    json!({"tab_id":7,"nav_seq":3,"url":"https://news.example/","title":"News","truncated":false,"nodes":nodes})
}

struct Run {
    requests: Vec<Value>,
    calls: Vec<String>,
    traced: String,
    answer: String,
}
impl Run {
    fn looks(&self) -> usize {
        self.calls
            .iter()
            .filter(|cap| *cap == look::CAPABILITY)
            .count()
    }
    fn saw(&self, request: usize) -> bool {
        self.requests[request].to_string().contains(PICTURE)
    }
}

/// A model that gives `replies` in turn, and an app that answers a look with `picture`.
fn run(replies: Vec<Value>, nodes: Value, picture: Value) -> Run {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/", server.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let asked = requests.clone();
    std::thread::spawn(move || {
        for message in replies {
            let mut stream = BufReader::new(server.accept().unwrap().0);
            let mut length = 0;
            loop {
                let mut line = String::new();
                stream.read_line(&mut line).unwrap();
                let line = line.to_ascii_lowercase();
                if let Some(value) = line.strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                if line.trim().is_empty() {
                    break;
                }
            }
            let mut body = vec![0; length];
            stream.read_exact(&mut body).unwrap();
            asked
                .lock()
                .unwrap()
                .push(serde_json::from_slice(&body).unwrap());
            let body = json!({"choices":[{"message":message}]}).to_string();
            let head = "HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length";
            write!(stream.get_mut(), "{head}: {}\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    let traced = Arc::new(Mutex::new(String::new()));
    let log = traced.clone();
    let planner = Planner::with_endpoint("gpt-5.4".into(), endpoint)
        .unwrap()
        .with_trace(move |step, value| *log.lock().unwrap() += &format!("{step} {value}\n"));
    let catalog = [
        "browser.open",
        "browser.snapshot",
        "browser.edit",
        "browser.add_script",
    ]
        .map(|name| json!({"name":name,"parameters":{"type":"object"}}));
    let mut calls = Vec::new();
    let answer = planner
        .run(
            "k",
            "hide the ads on news.example in Chrome",
            &catalog,
            |cap, args| {
                calls.push(cap.to_owned());
                Ok(match cap {
                    "browser.edit" => json!({"tab_id":7,"nav_seq":3,"completed":1,
                    "changed":u8::from(args["edits"][0]["xpath"] != "//nothing"),"undoable":1,
                    "stop":"done","snapshot":page(nodes.clone())}),
                    look::CAPABILITY => picture.clone(),
                    _ => page(nodes.clone()),
                })
            },
        )
        .unwrap();
    let requests = requests.lock().unwrap().clone();
    let traced = traced.lock().unwrap().clone();
    Run {
        requests,
        calls,
        traced,
        answer,
    }
}

fn remove(xpath: &str) -> Value {
    edit(json!([{"kind":"remove","xpath":xpath}]))
}

#[test]
fn a_broken_page_is_seen_and_taken_back() {
    // The rule for the ads also took the article. The text outline can't show the layout.
    let done = run(
        vec![
            open(),
            remove("//*[contains(@class,'ad')]"),
            edit(json!([{"kind":"undo","steps":1}])),
            say("That took the article too, so I undid it."),
        ],
        json!([]),
        json!({"tab_id":7,"data":PICTURE}),
    );
    assert_eq!(done.answer, "That took the article too, so I undid it.");
    // The change is made before the picture is asked for, and undoing needs no second one.
    assert_eq!(
        done.calls,
        [
            "browser.open",
            "browser.edit",
            look::CAPABILITY,
            "browser.edit"
        ]
    );
    let last = done.requests[2]["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap();
    assert_eq!(last["content"][1]["image_url"]["detail"], "low");
    assert!(
        last["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("undo it")
    );
}

#[test]
fn the_picture_is_in_one_request_and_no_log() {
    let done = run(
        vec![
            open(),
            remove("//aside"),
            call("chrome_snapshot", json!({"tab_id":7})),
            say("Done."),
        ],
        json!([]),
        json!({"tab_id":7,"data":PICTURE}),
    );
    assert!(done.saw(2) && !done.saw(0) && !done.saw(1) && !done.saw(3));
    assert!(done.traced.contains("page_check") && done.traced.contains("\"bytes\":10"));
    assert!(!done.traced.contains(PICTURE));
}

#[test]
fn a_refusal_gives_the_model_no_picture() {
    // What the app says for a blocked site and a switched-off setting.
    for code in ["permission_denied", "turned_off"] {
        let done = run(
            vec![open(), remove("//aside"), say("Done.")],
            json!([]),
            json!({"error":code}),
        );
        assert_eq!(done.answer, "Done.");
        assert_eq!(done.looks(), 1);
        assert!(
            !done
                .requests
                .iter()
                .any(|r| r.to_string().contains("image_url"))
        );
    }
}

#[test]
fn a_plain_edit_and_a_miss_are_not_looked_at() {
    let picture = json!({"tab_id":7,"data":PICTURE});
    let dark = edit(json!([{"kind":"look","look":"dark"}]));
    let words = edit(json!([{"kind":"replace","find":"a","with":"b"}]));
    for plain in [dark, words, remove("//nothing")] {
        let done = run(
            vec![open(), plain, say("Done.")],
            json!([]),
            picture.clone(),
        );
        assert_eq!(done.looks(), 0);
    }
}

#[test]
fn a_later_edit_that_leaves_the_page_drops_the_pending_picture() {
    let edits = json!([{"kind":"remove","xpath":"//aside"}]);
    let done = json!({"tab_id":7,"nav_seq":3,"changed":1,"stop":"done"});
    for later in [
        json!({"tab_id":7,"changed":1,"stop":"navigated"}),
        json!({"error":"conflict"}),
    ] {
        let mut check = look::Check::default();
        check.after("browser.edit", &edits, &done);
        check.after("browser.edit", &edits, &later);
        assert_eq!(check.take(), None, "{later}");
    }
}

#[test]
fn a_press_a_script_or_another_page_drops_the_pending_picture() {
    let edits = json!([{"kind":"remove","xpath":"//aside"}]);
    let done = json!({"tab_id":7,"nav_seq":3,"changed":1,"stop":"done"});
    let pending = |capability: &str, result: Value| {
        let mut check = look::Check::default();
        check.after("browser.edit", &edits, &done);
        check.after(capability, &Value::Null, &result);
        check.take()
    };
    let same = json!({"tab_id":7,"nav_seq":3});
    let moved = json!({"tab_id":7,"nav_seq":4});
    for capability in ["browser.press", "browser.add_script", "browser.batch"] {
        assert_eq!(pending(capability, same.clone()), None, "{capability}");
    }
    assert_eq!(pending("browser.snapshot", moved), None);
    assert_eq!(pending("browser.snapshot", same.clone()), Some(same));
}

#[test]
fn a_script_in_the_same_reply_as_an_edit_is_not_looked_past() {
    let mut both = remove("//aside");
    let mut script = call(
        "chrome_add_script",
        json!({"tab_id":7,"code":"return 1","summary":"Adds a button"}),
    )["tool_calls"][0]
        .clone();
    script["id"] = json!("d");
    both["tool_calls"].as_array_mut().unwrap().push(script);
    let done = run(
        vec![open(), both, say("Done.")],
        json!([]),
        json!({"tab_id":7,"data":PICTURE}),
    );
    assert!(done.calls.iter().any(|cap| cap == "browser.add_script"));
    assert_eq!(done.looks(), 0);
}

#[test]
fn a_password_page_and_a_payment_page_are_looked_at() {
    for field in [
        json!({"ref":"e1","role":"password","name":"Password","interactive":true}),
        json!({"ref":"e1","role":"textbox","name":"Card number","interactive":true}),
    ] {
        let done = run(
            vec![open(), remove("//aside"), say("Done.")],
            json!([field]),
            json!({"tab_id":7,"data":PICTURE}),
        );
        assert_eq!(done.looks(), 1);
        assert!(done.saw(2));
    }
}

#[test]
fn a_turn_has_two_pictures_at_most() {
    let done = run(
        vec![
            open(),
            remove("//aside"),
            remove("//nav"),
            remove("//footer"),
            say("Done."),
        ],
        json!([]),
        json!({"tab_id":7,"data":PICTURE}),
    );
    assert_eq!(done.looks(), 2);
    assert!(!done.saw(4));
}
