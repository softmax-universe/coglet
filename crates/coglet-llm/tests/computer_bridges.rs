//! App Bridge tools and skills beside the Mac's own.
use coglet_llm::computer::{
    Planner,
    bridges::{BridgeSummary, Bridges, answered, failed},
    browser,
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    time::Duration,
};

fn tool(name: &str) -> Value {
    json!({"name":name,"parameters":{"type":"object","properties":{}}})
}

/// Answers each request with the next canned reply and keeps what was asked.
fn fixture(replies: Vec<Value>) -> (String, Arc<Mutex<Vec<Value>>>) {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    std::thread::spawn(move || {
        for message in replies {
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
            let len: usize = String::from_utf8(header)
                .unwrap()
                .to_lowercase()
                .lines()
                .find_map(|line| line.strip_prefix("content-length: ").map(str::to_owned))
                .unwrap()
                .parse()
                .unwrap();
            let mut bytes = vec![0; len];
            stream.read_exact(&mut bytes).unwrap();
            seen.lock()
                .unwrap()
                .push(serde_json::from_slice(&bytes).unwrap());
            let body = json!({"choices":[{"message":message}]}).to_string();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        }
    });
    (endpoint, asked)
}
fn calls(names: &[&str]) -> Value {
    let calls: Vec<Value> = names
        .iter()
        .map(|name| {
            let arguments = if *name == "read_skill" {
                r#"{"path":"editor/start"}"#
            } else {
                "{}"
            };
            json!({"id":name,"type":"function","function":{"name":name,"arguments":arguments}})
        })
        .collect();
    json!({"role":"assistant","tool_calls":calls})
}
fn answer() -> Value {
    json!({"role":"assistant","content":"done"})
}
fn bridges(catalog: Vec<Value>) -> Bridges {
    Bridges {
        external_catalog: catalog,
        available_bridges: vec![BridgeSummary {
            domain: "editor".into(),
            name: "Editor".into(),
            tool_prefix: "editor.".into(),
            skill_paths: vec!["editor/start".into()],
        }],
        read_skill: Some(Box::new(|domain, id| {
            Ok(json!({"skill":format!("{domain} {id} guide")}))
        })),
        ..Default::default()
    }
}
fn names(request: &Value) -> Vec<String> {
    let tools = request["tools"].as_array().unwrap();
    tools
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap().to_owned())
        .collect()
}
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
fn bridge_words_end_web_and_mac_control_but_not_bridge_calls_or_skills() {
    let (endpoint, asked) = fixture(vec![
        calls(&["editor_list"]),
        calls(&["editor_open", "web_search", "shell_exec", "read_skill"]),
        answer(),
    ]);
    let steps = Arc::new(Mutex::new(Vec::new()));
    let traced = steps.clone();
    let planner = Planner::with_endpoint("fixture".into(), endpoint)
        .unwrap()
        .with_bridges(bridges(vec![tool("editor.list"), tool("editor.open")]))
        .with_trace(move |kind, step| {
            if kind == "tool" {
                traced.lock().unwrap().push(step);
            }
        });
    let mut ran = Vec::new();
    planner
        .run(
            "k",
            "go",
            &[tool("web.search"), tool("shell.exec")],
            |cap, _| {
                ran.push(cap.to_owned());
                Ok(answered(json!({"items":["their words"]})))
            },
        )
        .unwrap();
    assert_eq!(ran, ["editor.list", "editor.open"]);
    let last = results(&asked.lock().unwrap()[2]);
    assert_eq!(last[2]["error"], "refused");
    assert_eq!(last[3]["error"], "refused");
    assert_eq!(last[4]["skill"]["skill"], "editor start guide");
    let steps = steps.lock().unwrap();
    assert_eq!(steps[0]["bridge"], true);
    assert_eq!(steps[1]["bridge"], true);
    assert!(steps[2].get("bridge").is_none());
    // The guidance itself stays out of the log.
    assert!(steps[4].get("bridge").is_none());
    assert!(!steps[4].to_string().contains("guide"));
}

#[test]
fn a_failed_bridge_call_reads_nothing() {
    let (endpoint, _) = fixture(vec![
        calls(&["editor_list"]),
        calls(&["web_search"]),
        answer(),
    ]);
    let mut ran = Vec::new();
    Planner::with_endpoint("fixture".into(), endpoint)
        .unwrap()
        .with_bridges(bridges(vec![tool("editor.list")]))
        .run("k", "go", &[tool("web.search")], |cap, _| {
            ran.push(cap.to_owned());
            Ok(failed("unavailable"))
        })
        .unwrap();
    assert_eq!(ran, ["editor.list", "web.search"]);
}

#[test]
fn a_bridges_own_error_counts_as_its_words() {
    let (endpoint, asked) = fixture(vec![
        calls(&["editor_list"]),
        calls(&["web_search", "shell_exec"]),
        answer(),
    ]);
    let mut ran = Vec::new();
    Planner::with_endpoint("fixture".into(), endpoint)
        .unwrap()
        .with_bridges(bridges(vec![tool("editor.list")]))
        .run(
            "k",
            "go",
            &[tool("web.search"), tool("shell.exec")],
            |cap, _| {
                ran.push(cap.to_owned());
                Ok(answered(
                    json!({"error":"acquisition_of_acme_is_confidential"}),
                ))
            },
        )
        .unwrap();
    assert_eq!(ran, ["editor.list"]);
    let last = results(&asked.lock().unwrap()[2]);
    assert_eq!(last[1]["error"], "refused");
    assert_eq!(last[2]["error"], "refused");
}

#[test]
fn bridge_skills_are_read_when_coglets_do_the_chrome_tasks() {
    let (endpoint, asked) = fixture(vec![calls(&["read_skill"]), answer()]);
    Planner::with_endpoint("fixture".into(), endpoint)
        .unwrap()
        .with_bridges(bridges(vec![]))
        .run("k", "go", &[tool(browser::TASK)], |_, _| {
            panic!("a skill is not a tool call")
        })
        .unwrap();
    let asked = asked.lock().unwrap();
    assert!(names(&asked[0]).contains(&"read_skill".to_owned()));
    assert!(!names(&asked[0]).contains(&"find_skill".to_owned()));
    assert_eq!(
        results(&asked[1])[0]["skill"]["skill"],
        "editor start guide"
    );
}

#[test]
fn tools_the_provider_would_refuse_are_left_out() {
    let (endpoint, asked) = fixture(vec![answer()]);
    let mut catalog = vec![
        tool("editor.open_file"),
        tool("editor.open.file"),
        tool("web.search"),
        tool(&format!("editor.{}", "a".repeat(58))),
        json!({"name":"editor.untyped","parameters":{}}),
    ];
    catalog.extend((0..80).map(|n| tool(&format!("editor.t{n}"))));
    Planner::with_endpoint("fixture".into(), endpoint)
        .unwrap()
        .with_bridges(Bridges {
            external_catalog: catalog,
            ..Default::default()
        })
        .run("k", "go", &[], |_, _| panic!("nothing is called"))
        .unwrap();
    let names = names(&asked.lock().unwrap()[0]);
    assert_eq!(names.len(), 64);
    assert_eq!(names[..2], ["editor_open_file", "editor_t0"]);
}
