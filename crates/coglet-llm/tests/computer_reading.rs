//! Chrome tasks through the Computer planner: argument shaping, page rendering,
//! the after-page tool fence and budgets, against a loopback provider.
use coglet_llm::computer::{Planner, browser::OPERATIONS};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    time::Duration,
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
fn page(tab: u64, nav: u64, name: &str) -> Value {
    json!({"tab_id":tab,"nav_seq":nav,"url":"https://shop.example/","title":"Shop","truncated":false,
        "nodes":[{"ref":"e1","role":"button","name":name,"interactive":true,"disabled":false}]})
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
/// Tool results the model has been given, in order.
fn results(request: &Value) -> Vec<Value> {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| serde_json::from_str(m["content"].as_str().unwrap()).unwrap())
        .collect()
}

#[test]
fn single_operation_planner_reads_every_part_before_targeted_edit() {
    let (planner, requests, server) = provider(5, |turn, request| match turn {
        0 => {
            assert!(
                request["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|t| t["function"]["name"] == "chrome_look")
            );
            calls(vec![call("chrome_use_open_tab", json!({}))])
        }
        1 => calls(vec![call("chrome_look", json!({"tab_id":7}))]),
        2 => {
            let part = results(request).pop().unwrap();
            assert_eq!(part["text_cut"], true);
            assert_eq!(part["text_end"], 12000);
            assert_eq!(part["text_bytes"], 12006);
            calls(vec![call(
                "chrome_look",
                json!({"tab_id":7,"text_offset":part["next_text_offset"]}),
            )])
        }
        3 => {
            let part = results(request).pop().unwrap();
            assert_eq!(part["untrusted_text"], "Ending");
            assert_eq!(part["text_cut"], false);
            assert_eq!(part["source_cut"], false);
            assert!(part.get("next_text_offset").is_none());
            calls(vec![call(
                "chrome_edit",
                json!({"tab_id":7,"scope":"targeted","edits":[{"kind":"style","refs":["e1"],"css":"color:red"}]}),
            )])
        }
        _ => say("Read both parts and marked the requested passage."),
    });
    let mut reads = 0;
    let mut edits = 0;
    planner.run("k", "annotate this Chrome page", &catalog(), |cap, args| {
        Ok(match cap {
            "browser.use_open_tab" => page(7, 3, "Article"),
            "browser.extract" => {
                assert_eq!(args, json!({"tab_id":7,"mode":"article","max_bytes":65536}));
                reads += 1;
                json!({"tab_id":7,"nav_seq":3,"text":"a".repeat(12000)+"Ending","truncated":false})
            }
            "browser.edit" => {
                assert_eq!(reads, 2);
                assert!(args.get("scope").is_none());
                assert_eq!(args["nav_seq"], 3);
                edits += 1;
                json!({"completed":1,"stop":"done","snapshot":page(7,3,"Article")})
            }
            _ => panic!("unexpected {cap}"),
        })
    }).unwrap();
    server.join().unwrap();
    assert_eq!(edits, 1);
    assert_eq!(requests.lock().unwrap().len(), 5);
}

#[test]
fn paginated_look_after_navigation_preserves_old_refs_navigation() {
    let (planner, _, server) = provider(5, |turn, request| match turn {
        0 => calls(vec![call("chrome_use_open_tab", json!({}))]),
        1 => calls(vec![call("chrome_look", json!({"tab_id":7}))]),
        2 => {
            let part = results(request).pop().unwrap();
            calls(vec![call(
                "chrome_look",
                json!({"tab_id":7,"text_offset":part["next_text_offset"]}),
            )])
        }
        3 => calls(vec![call(
            "chrome_edit",
            json!({"tab_id":7,"scope":"targeted","edits":[{"kind":"style","refs":["e1"],"css":"color:red"}]}),
        )]),
        _ => {
            assert_eq!(results(request).pop().unwrap()["error"], "conflict");
            say("The page changed; the old ref cannot be used.")
        }
    });
    let mut reads = 0;
    let mut edits = 0;
    planner
        .run("k", "annotate this Chrome page", &catalog(), |cap, args| {
            Ok(match cap {
                "browser.use_open_tab" => page(7, 3, "Original article"),
                "browser.extract" => {
                    // The tab navigated after its ref-bearing snapshot; extraction
                    // exposes text from navigation 4, but no refs from that page.
                    reads += 1;
                    json!({"tab_id":7,"nav_seq":4,"text":"b".repeat(12001),"truncated":false})
                }
                "browser.edit" => {
                    assert_eq!(reads, 2);
                    assert_eq!(args["edits"][0]["refs"], json!(["e1"]));
                    assert_eq!(
                        args["nav_seq"], 3,
                        "text-only look must not rebind old refs to navigation 4"
                    );
                    edits += 1;
                    // The extension rejects navigation 3 on the now-current page 4.
                    json!({"error":"conflict"})
                }
                _ => panic!("unexpected {cap}"),
            })
        })
        .unwrap();
    server.join().unwrap();
    assert_eq!(edits, 1);
}

#[test]
fn pagination_is_utf8_safe_reports_source_limit_and_restarts_changed_text() {
    use coglet_llm::computer::browser::Session;
    let (_, _, schema) = coglet_llm::computer::browser::tool("browser.edit").unwrap();
    assert_eq!(
        schema["properties"]["scope"]["enum"],
        json!(["whole_page", "targeted"])
    );
    let mut session = Session::new(std::time::SystemTime::now());
    session.result("browser.use_open_tab", &page(7, 3, "Article"));
    session.begin_reply();
    let text = "é".repeat(6001);
    let raw = json!({"tab_id":7,"text":text,"truncated":true});
    session
        .request("browser.extract", json!({"tab_id":7,"text_offset":0}))
        .unwrap();
    let first = session.result("browser.extract", &raw);
    assert_eq!(first["next_text_offset"], 12000);
    session
        .request("browser.extract", json!({"tab_id":7,"text_offset":12000}))
        .unwrap();
    let last = session.result("browser.extract", &raw);
    assert_eq!(last["untrusted_text"], "é");
    assert_eq!(last["source_cut"], true);
    assert_eq!(last["text_cut"], false);
    session
        .request("browser.extract", json!({"tab_id":7,"text_offset":12000}))
        .unwrap();
    let changed = session.result("browser.extract", &json!({"tab_id":7,"text":"different"}));
    assert_eq!(changed["text_changed"], true);
    assert!(changed.get("untrusted_text").is_none());
    assert!(
        session
            .request("browser.extract", json!({"tab_id":7,"text_offset":-1}))
            .is_err()
    );
}
