use coglet_llm::computer::{Planner, private};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    time::Duration,
};

fn tool(name: &str) -> Value {
    json!({"name":name,"parameters":{"type":"object","properties":{},"additionalProperties":true}})
}

fn call(id: &str, name: &str) -> Value {
    json!({"id":id,"type":"function","function":{"name":name,"arguments":"{}"}})
}

// Exercise the planner's real dispatch fence, not just its classification helper.
fn check_turn(cap: &str, result: Value, private_text: bool) {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/", listener.local_addr().unwrap());
    let replies = [
        json!({"role":"assistant","tool_calls":[call("1", &cap.replace('.', "_"))]}),
        json!({"role":"assistant","tool_calls":[call("2", "web_search"), call("3", "web_fetch"), call("4", "clipboard_write")]}),
        json!({"role":"assistant","content":"done"}),
    ];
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
            let req: Value = serde_json::from_slice(&bytes).unwrap();
            if index == 2 && private_text {
                let results: Vec<Value> = req["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|m| m["role"] == "tool")
                    .map(|m| serde_json::from_str(m["content"].as_str().unwrap()).unwrap())
                    .collect();
                assert_eq!(results.len(), 4);
                for result in &results[1..] {
                    assert_eq!(result["error"], "refused");
                    assert_eq!(result["note"], private::REFUSED);
                }
            }
            let body = json!({"choices":[{"message":message}]}).to_string();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        }
    });
    let planner = Planner::with_endpoint("fixture".into(), endpoint).unwrap();
    let mut seen = Vec::new();
    planner
        .run(
            "k",
            "inspect the PDF",
            &[
                tool(cap),
                tool("web.search"),
                tool("web.fetch"),
                tool("clipboard.write"),
            ],
            |name, _| {
                seen.push(name.to_owned());
                Ok(if name == cap {
                    result.clone()
                } else {
                    json!({})
                })
            },
        )
        .unwrap();
    server.join().unwrap();
    if private_text {
        assert_eq!(seen, [cap]);
    } else {
        // Search/fetch have their own argument validation. Clipboard dispatch is
        // independent and proves the private fence stayed open for metadata only.
        assert!(
            seen.iter().any(|name| name == "clipboard.write"),
            "{seen:?}"
        );
    }
}

#[test]
fn pdf_selection_readback_blocks_outward_calls() {
    let selected =
        json!({"id":"pdf", "kind":"pdf", "state":{"page":1,"selection":"private PDF words"}});
    for cap in ["display.show_pdf", "display.update_pdf", "display.list"] {
        let result = if cap == "display.list" {
            json!({"surfaces":[{"kind":"text"}, selected.clone()]})
        } else {
            selected.clone()
        };
        assert!(private::read(cap, &result));
        check_turn(cap, result, true);
    }
}

#[test]
fn pdf_metadata_and_ordinary_lists_do_not_close_the_private_fence() {
    for result in [
        json!({"surfaces":[]}),
        json!({"surfaces":[{"id":"card","kind":"text","title":"Status"}]}),
        json!({"surfaces":[{"kind":"pdf","state":{"page":2,"selection":""}}]}),
        json!({"surfaces":[{"kind":"pdf","state":{"page":2}}]}),
    ] {
        assert!(!private::read("display.list", &result));
        check_turn("display.list", result, false);
    }
    for cap in ["display.show_pdf", "display.update_pdf"] {
        assert!(!private::read(cap, &json!({"state":{"selection":""}})));
        assert!(!private::read(
            cap,
            &json!({"error":"Denied","state":{"selection":"not returned"}})
        ));
    }
}
