//! Chrome tasks through the Computer planner: argument shaping, page rendering,
//! the after-page tool fence and budgets, against a loopback provider.
use coglet_llm::computer::{
    Planner,
    browser::OPERATIONS,
};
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

