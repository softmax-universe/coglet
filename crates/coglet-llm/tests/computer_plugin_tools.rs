use coglet_llm::computer::{CAPABILITIES, Planner, browser, private};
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
fn applescript_private_reads_block_note_creation_and_other_actions() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    for read in [
        "applescript.search_notes",
        "applescript.finder_selection",
        "applescript.unread_mail",
    ] {
        let call = |id: &str, name: &str| json!({"id":id,"type":"function","function":{"name":name,"arguments":"{}"}});
        let (endpoint, server) = fixture(
            vec![
                json!({"role":"assistant","tool_calls":[call("1", &read.replace('.', "_"))]}),
                json!({"role":"assistant","tool_calls":[call("2", "applescript_create_note"), call("3", "chrome_open")]}),
                json!({"role":"assistant","content":"done"}),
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
                }
            },
        );
        let planner = Planner::with_endpoint("fixture".into(), endpoint).unwrap();
        let mut seen = Vec::new();
        planner
            .run(
                "k",
                "read it",
                &[
                    tool(read),
                    tool("applescript.create_note"),
                    tool("browser.open"),
                ],
                |cap, _| {
                    seen.push(cap.to_owned());
                    Ok(json!({"untrusted_text":"private words"}))
                },
            )
            .unwrap();
        assert_eq!(seen, [read]);
        server.join().unwrap();
    }
}

/// Match the adapter's conservative six-byte control-character budget and drive
/// the real planner serialization path, including its 65,536-byte check.
#[test]
fn applescript_escape_heavy_results_do_not_abort_the_turn() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let tabs = "\t".repeat(20_480);
    assert!(tabs.len() < 60_000);
    // The adapter rejects this conservatively even though serde uses short tab escapes.
    for result in [
        json!({"error":"ResultTooLarge","note":"The complete result exceeds the JSON size limit. Narrow the request."}),
        json!({"untrusted_text":"\u{01}".repeat((65_536 - 1024) / 6)}),
    ] {
        assert!(serde_json::to_vec(&result).unwrap().len() <= 65_536);
        let expected = result.clone();
        let (endpoint, server) = fixture(
            vec![
                json!({"role":"assistant","tool_calls":[{"id":"1","type":"function","function":{"name":"applescript_search_notes","arguments":"{}"}}]}),
                json!({"role":"assistant","content":"done"}),
            ],
            move |index, req| {
                if index == 1 {
                    let message = req["messages"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|m| m["role"] == "tool")
                        .unwrap();
                    let encoded = message["content"].as_str().unwrap();
                    assert!(encoded.len() <= 65_536);
                    assert_eq!(serde_json::from_str::<Value>(encoded).unwrap(), expected);
                }
            },
        );
        let planner = Planner::with_endpoint("fixture".into(), endpoint).unwrap();
        assert_eq!(
            planner
                .run(
                    "k",
                    "find notes",
                    &[tool("applescript.search_notes")],
                    |_, _| Ok(result.clone())
                )
                .unwrap(),
            "done"
        );
        server.join().unwrap();
    }
}

#[test]
fn capability_list_has_plugin_tools_and_unique_aliases() {
    for name in [
        "display.show",
        "display.close",
        "display.list",
        "apps.launch",
        "apps.quit",
        "screen_share.connect",
        "music.now_playing",
        "music.control",
        "music.play",
        "system.volume",
        "applescript.search_notes",
        "applescript.create_note",
        "applescript.finder_selection",
        "applescript.unread_mail",
        "reminders.set",
        "reminders.list",
        "reminders.cancel",
        "calendar.events",
        "slack.search",
        "github.notifications",
        "gmail.search",
        "clipboard.write",
    ] {
        assert!(CAPABILITIES.contains(&name), "{name}");
    }
    let mut aliases: Vec<String> = CAPABILITIES.iter().map(|c| c.replace('.', "_")).collect();
    aliases.sort();
    aliases.dedup();
    assert_eq!(aliases.len(), CAPABILITIES.len());
    // Changing the Mac's volume is an effect that page or private words must not cause.
    assert!(!browser::allowed_after_page("system.volume"));
    assert!(!private::allowed_after("system.volume"));
