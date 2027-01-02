//! App Bridges through the running host: a `planner: true` domain is served by the
//! planner, with its own tools and skills and those of the other bridges.
use super::hermetic::{request, response};
use super::progress::{endpoint, next, say};
use coglet_hub::{
    Kernel,
    app_presence::{DEFAULT_TTS_ENDPOINT, Settings, clock, runtime::Runtime, socket},
    operator::socket::StateLock,
};
use coglet_proto::conversation::{self, Conversation, Message, OFFER_V10};
use iroh::SecretKey;
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Duration};
use tokio::{
    net::{TcpListener, UnixStream},
    time::timeout,
};

fn tool(name: &str) -> Value {
    json!({"name":name,"parameters":{"type":"object","properties":{}}})
}
async fn frame(stream: &mut UnixStream) -> Value {
    timeout(Duration::from_secs(10), socket::read(stream))
        .await
        .unwrap()
        .unwrap()
}
async fn register(root: &std::path::Path, registration: Value) -> UnixStream {
    let mut stream = UnixStream::connect(root.join("domains.sock"))
        .await
        .unwrap();
    socket::write(&mut stream, &registration).await.unwrap();
    assert_eq!(frame(&mut stream).await["kind"], "registered");
    stream
}
async fn answer(stream: &mut UnixStream, call: &Value, result: Value) {
    let reply = json!({"kind":"tool_result","id":call["id"],"result":result});
    socket::write(stream, &reply).await.unwrap();
}
fn calls(names: &[(&str, Value)]) -> Value {
    let calls: Vec<Value> = names
        .iter()
        .enumerate()
        .map(|(n, (name, args))| {
            json!({"id":format!("c{n}"),"type":"function",
                "function":{"name":name,"arguments":args.to_string()}})
        })
        .collect();
    json!({"role":"assistant","content":null,"tool_calls":calls})
}
/// The planner's next request, answered with `reply`.
async fn planner(llm: &TcpListener, reply: Value) -> Value {
    let (stream, asked) = request(llm, "/v1/chat/completions").await;
    let body = json!({"choices":[{"message":reply}]}).to_string();
    response(stream, "application/json", body.as_bytes()).await;
    asked
}
async fn done(app: &mut Conversation) {
    while !matches!(next(app).await, Message::TurnDone { .. }) {}
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bridged_app_gets_the_planner_with_every_bridges_tools() {
    let llm = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let llm_endpoint = format!("http://{}/v1/chat/completions", llm.local_addr().unwrap());
    let root = tempfile::Builder::new()
        .prefix("bridge-")
        .tempdir_in(".")
        .unwrap();
    let root_path = std::path::Path::new(root.path().file_name().unwrap());
    std::fs::set_permissions(root_path, std::fs::Permissions::from_mode(0o700)).unwrap();
    let lock = StateLock::acquire(root_path).unwrap();
    let (hub, device) = (endpoint().await, endpoint().await);
    let sample = clock::resume(root_path).unwrap();
    let kernel =
        Kernel::open_with_presence_clock(root_path, hub.id(), Arc::new(|| Some(1)), sample.clone())
            .unwrap();
    let runtime = Runtime::start(
        root_path,
        &lock,
        kernel,
        &hub,
        Settings {
            paired_device: device.id().to_string(),
            face_coglet: format!("coglet:{}", SecretKey::generate().public()),
            openai_scope: "openai.inference".into(),
            model: "gpt-5.4".into(),
            cleaner_model: "off".into(),
            cogent: None,
            web_presence: None,
            language: None,
            tts_endpoint: DEFAULT_TTS_ENDPOINT.into(),
            llm_endpoint,
        },
        sample,
        Some("hermetic-fixture-key".into()),
    )
    .await
    .unwrap();
    let service = runtime.face.clone();
    let accepting = hub.clone();
    let accept = tokio::spawn(async move {
        while let Some(incoming) = accepting.accept().await {
            let service = service.clone();
            tokio::spawn(async move { service.serve_connection(incoming.await.unwrap()).await });
        }
    });
    let host = hub.id().to_string();
    let mut computer = register(
        root_path,
        json!({"kind":"register","domain":"computer","device":host,"match_rules":[],
            "catalog":[tool("web.search")]}),
    )
    .await;
    let mut editor = register(
        root_path,
        json!({"kind":"register","domain":"antigravity","device":host,"planner":true,
            "match_rules":[{"app_bundle_id":"com.google.antigravity"}],
            "place":{"name":"Antigravity","icon":null},
            "catalog":[tool("antigravity.list")],
            "skills":[{"id":"start","name":"Start","summary":"How to start"}]}),
    )
    .await;
    // Headless: never in front, there for its tools.
    let mut tracker = register(
        root_path,
        json!({"kind":"register","domain":"tracker","device":host,"planner":true,
            "match_rules":[],"catalog":[tool("tracker.search")]}),
    )
    .await;

    let addr = iroh::EndpointAddr::from_parts(
        hub.id(),
        hub.addr().ip_addrs().map(|a| iroh::TransportAddr::Ip(*a)),
    );
    let mut app = Conversation::connect_offering(&device, addr, &OFFER_V10)
        .await
        .unwrap();
    conversation::write(&mut app.send, &Message::ReplyMode { audio: false })
        .await
        .unwrap();
    conversation::write(
        &mut app.send,
        &Message::ForegroundChanged {
            seq: 1,
            app_bundle_id: "com.google.antigravity".into(),
            app_name: "Antigravity".into(),
            executable_name: "antigravity".into(),
            process_tag: None,
        },
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;

    say(&mut app, "first").await;
    let skill = json!({"path":"antigravity/start"});
    let asked = planner(&llm, calls(&[("read_skill", skill)])).await;
    let offered: Vec<&str> = asked["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        offered,
        [
            "web_search",
            "antigravity_list",
            "tracker_search",
            "read_skill"
        ]
    );
    let told = asked["messages"].to_string();
    assert!(told.contains("currently in \\\"Antigravity\\\""), "{told}");
    assert!(told.contains("antigravity/start"));

    let read = frame(&mut editor).await;
    assert_eq!(read["capability"], "skills.read");
    assert_eq!(read["arguments"], json!({"id":"start"}));
    answer(&mut editor, &read, json!({"text":"List first."})).await;
    let both = [
        ("antigravity_list", json!({})),
        ("tracker_search", json!({})),
    ];
    let asked = planner(&llm, calls(&both)).await;
    assert!(asked["messages"].to_string().contains("List first."));
    for (bridge, cap) in [
        (&mut editor, "antigravity.list"),
        (&mut tracker, "tracker.search"),
    ] {
        let call = frame(bridge).await;
        assert_eq!(call["capability"], cap);
        assert_eq!(call["turn_id"], "first");
        assert!(call["expires_at"].as_f64().is_some());
        // One looks like a failure of the host's. It is the bridge's all the same.
        answer(bridge, &call, json!({"error":"deadline_exceeded"})).await;
    }
    // After a bridge's words, nothing goes to the web.
    planner(
        &llm,
        calls(&[("web_search", json!({"query":"their words"}))]),
    )
    .await;
    let asked = planner(&llm, json!({"role":"assistant","content":"Two items."})).await;
    let last = asked["messages"].as_array().unwrap().last().unwrap();
    assert!(last["content"].as_str().unwrap().contains("refused"));
    done(&mut app).await;

    // The exchange is remembered, and a cancel reaches the bridge.
    say(&mut app, "second").await;
    let asked = planner(&llm, calls(&[("antigravity_list", json!({}))])).await;
    assert!(asked["messages"].to_string().contains("Two items."));
    let call = frame(&mut editor).await;
    assert_eq!(call["turn_id"], "second");
    conversation::write(
        &mut app.send,
        &Message::ConversationCancel {
            turn_id: "second".into(),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        frame(&mut editor).await,
        json!({"kind":"cancel","turn_id":"second"})
    );
    // The computer was never asked to do anything.
    assert!(
        timeout(Duration::from_millis(200), socket::read(&mut computer))
            .await
            .is_err()
    );
    app.connection.close(0u32.into(), b"done");
    accept.abort();
    runtime.shutdown().await;
    device.close().await;
}
