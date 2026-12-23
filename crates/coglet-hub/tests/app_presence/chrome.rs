//! A request that names Chrome reaches the app's Chrome tools while Minecraft
//! is in front, and other requests still go to Minecraft.
use super::hermetic::{request, response};
use coglet_hub::{
    Kernel,
    app_presence::{Settings, clock, runtime::Runtime, socket},
    operator::socket::StateLock,
};
use coglet_proto::conversation::{self, Conversation, Message, Source, VERSION_V3};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};
use tokio::{
    net::{TcpListener, UnixStream},
    time::timeout,
};

async fn endpoint(alpns: Vec<Vec<u8>>) -> Endpoint {
    Endpoint::builder(presets::Minimal)
        .alpns(alpns)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
        .unwrap()
        .bind()
        .await
        .unwrap()
}
async fn frame(stream: &mut UnixStream) -> Value {
    timeout(Duration::from_secs(5), socket::read(stream))
        .await
        .unwrap()
        .unwrap()
}
async fn register(root: &Path, registration: Value) -> UnixStream {
    let mut stream = UnixStream::connect(root.join("domains.sock"))
        .await
        .unwrap();
    socket::write(&mut stream, &registration).await.unwrap();
    assert_eq!(frame(&mut stream).await["kind"], "registered");
    stream
}
async fn say(c: &mut Conversation, turn: &str, text: &str) {
    let turn = Message::ConversationTurn {
        text: text.into(),
        turn_id: turn.into(),
        source: Source::Text,
        focus_seq: Some(1),
    };
    conversation::write(&mut c.send, &turn).await.unwrap();
}
/// The game's answer to one turn.
async fn play(game: &mut UnixStream, turn: &Value) {
    for reply in [
        json!({"id":turn["id"],"kind":"speech","text":"On it.","final_chunk":true}),
        json!({"id":turn["id"],"kind":"done"}),
    ] {
        socket::write(game, &reply).await.unwrap();
    }
}
/// Spoken text of `turn`, once it is done.
async fn finish(c: &mut Conversation, turn: &str) -> String {
    let mut spoken = String::new();
    loop {
        match timeout(Duration::from_secs(5), c.next())
            .await
            .unwrap()
            .unwrap()
        {
            Message::SpeechReply { turn_id, text, .. } if turn_id == turn => spoken += &text,
            Message::TurnDone { turn_id } if turn_id == turn => return spoken,
            Message::PresenceUpdate { .. } => {}
            other => panic!("unexpected reply: {other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn naming_chrome_beats_the_game_in_front() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let root = tempfile::Builder::new()
        .prefix("chrome-")
        .tempdir_in(".")
        .unwrap();
    let root = Path::new(root.path().file_name().unwrap());
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let logs = tempfile::tempdir().unwrap();
    let folder = logs.path().to_str().unwrap();
    std::fs::write(root.join("conversation-log-dir"), folder).unwrap();
    let lock = StateLock::acquire(root).unwrap();
    let hub = endpoint(vec![conversation::ALPN.to_vec()]).await;
    let device = endpoint(vec![]).await;
    let sample = clock::resume(root).unwrap();
    let kernel =
        Kernel::open_with_presence_clock(root, hub.id(), Arc::new(|| Some(1)), sample.clone())
            .unwrap();
    let llm = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let runtime = Runtime::start(
        root,
        &lock,
        kernel,
        &hub,
        Settings {
            paired_device: device.id().to_string(),
            face_coglet: format!("coglet:{}", SecretKey::generate().public()),
            openai_scope: "openai.inference".into(),
            model: "gpt-5.4".into(),
            cleaner_model: "off".into(),
            language: None,
            // Refuses at once, so replies arrive as text.
            tts_endpoint: "http://127.0.0.1:1/v1/audio/speech".into(),
            llm_endpoint: format!("http://{}/v1/chat/completions", llm.local_addr().unwrap()),
        },
        sample,
        Some("hermetic-fixture-key".into()),
    )
    .await
    .unwrap();
    let id = hub.id().to_string();
    let mut app = register(
        root,
        json!({"kind":"register","domain":"computer","device":id,"match_rules":[],
            "catalog":[{"name":"browser.open","parameters":{"type":"object"}},{"name":"context.now","parameters":{"type":"object"}}]}),
    )
    .await;
    let mut game = register(
        root,
        json!({"kind":"register","domain":"minecraft","device":id,
            "match_rules":[{"app_bundle_id":"net.minecraft"}]}),
    )
    .await;

    let pairing = runtime.face.handle().pairing().clone();
    let service = runtime.face.clone();
    let accept = tokio::spawn(async move {
        let connection = hub.accept().await.unwrap().await.unwrap();
        service.serve_connection(connection).await;
    });
    let addr = iroh::EndpointAddr::from_parts(
        pairing.hub.parse().unwrap(),
        pairing
            .addresses
            .iter()
            .map(|a| iroh::TransportAddr::Ip(a.parse().unwrap())),
    );
    let mut c = Conversation::connect_offering(&device, addr, &[VERSION_V3])
        .await
        .unwrap();
    let foreground = Message::ForegroundChanged {
        seq: 1,
        app_bundle_id: "net.minecraft".into(),
        app_name: "Minecraft".into(),
        executable_name: "java".into(),
        process_tag: None,
    };
    conversation::write(&mut c.send, &foreground).await.unwrap();

    say(&mut c, "game", "Mine some iron").await;
    let turn = frame(&mut game).await;
    assert_eq!(turn["kind"], "conversation_turn");
    assert_eq!(turn["text"], "Mine some iron");
    play(&mut game, &turn).await;
    assert_eq!(finish(&mut c, "game").await, "On it.");

    say(&mut c, "web", "Open the shop in Chrome").await;
    // Before planning, the hub asks what is on screen.
    let asked = frame(&mut app).await;
    assert_eq!(asked["capability"], "context.now");
    socket::write(
        &mut app,
        &json!({"kind":"tool_result","id":asked["id"],"result":{"app_in_front":"Notes"}}),
    )
    .await
    .unwrap();
    let (stream, first) = request(&llm, "/v1/chat/completions").await;
    let facts = first["messages"][first["messages"].as_array().unwrap().len() - 2]["content"]
        .as_str()
        .unwrap();
    assert!(facts.contains("\"app_in_front\":\"Notes\""), "{facts}");
    // The next request waits its turn, but its facts are from when it was asked.
    say(&mut c, "mute", "Anything new in Chrome?").await;
    assert_eq!(frame(&mut app).await["capability"], "context.now");
    let open = json!({"choices":[{"message":{"role":"assistant","content":null,"tool_calls":[{
        "id":"c1","type":"function",
        "function":{"name":"chrome_open","arguments":"{\"url\":\"https://shop.example/\"}"}}]}}]});
    response(stream, "application/json", open.to_string().as_bytes()).await;
    let call = frame(&mut app).await;
    assert_eq!(call["capability"], "browser.open");
    assert_eq!(call["arguments"], json!({"url":"https://shop.example/"}));
    // The app refuses browser calls that don't name its own live turn.
    assert_eq!(call["turn_id"], "web");
    socket::write(
        &mut app,
        &json!({"kind":"tool_result","id":call["id"],"result":{"tab_id":1,"nav_seq":1,
            "url":"https://shop.example/","title":"Shop","nodes":[],"truncated":false}}),
    )
    .await
    .unwrap();
    let (stream, seen) = request(&llm, "/v1/chat/completions").await;
    let result = seen["messages"].as_array().unwrap().last().unwrap();
    assert!(result["content"].as_str().unwrap().contains("\"Shop\""));
    let done = json!({"choices":[{"message":{"role":"assistant","content":"The shop is open."}}]});
    response(stream, "application/json", done.to_string().as_bytes()).await;
    assert_eq!(finish(&mut c, "web").await, "The shop is open.");

    // An app that does not answer costs the facts, not the turn.
    let (stream, seen) = request(&llm, "/v1/chat/completions").await;
    let facts = seen["messages"][seen["messages"].as_array().unwrap().len() - 2].to_string();
    assert!(
        facts.contains("another app") && facts.contains("Notes"),
        "{facts}"
    );
    let done = json!({"choices":[{"message":{"role":"assistant","content":"No."}}]});
    response(stream, "application/json", done.to_string().as_bytes()).await;
    assert_eq!(finish(&mut c, "mute").await, "No.");

    // Without Chrome control in the app, the game keeps the request.
    drop(app);
    let _app = loop {
        let mut again = UnixStream::connect(root.join("domains.sock"))
            .await
            .unwrap();
        let plain = json!({"kind":"register","domain":"computer","device":id,"match_rules":[]});
        socket::write(&mut again, &plain).await.unwrap();
        // The hub may still be retiring the first registration.
        if frame(&mut again).await["kind"] == "registered" {
            break again;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    say(&mut c, "plain", "Open the shop in Chrome").await;
    let turn = frame(&mut game).await;
    assert_eq!(turn["text"], "Open the shop in Chrome");
    play(&mut game, &turn).await;
    assert_eq!(finish(&mut c, "plain").await, "On it.");

    c.connection.close(0u32.into(), b"done");
    accept.await.unwrap();
    runtime.shutdown().await;
    device.close().await;

    // The log has its own writer, which may still be finishing.
    let mut turns = Vec::new();
    for _ in 0..100 {
        turns = std::fs::read_dir(logs.path())
            .unwrap()
            .flat_map(|f| std::fs::read_to_string(f.unwrap().path()))
            .flat_map(|t| t.lines().map(str::to_owned).collect::<Vec<_>>())
            .filter_map(|l| serde_json::from_str::<Value>(&l).ok())
            .collect();
        if turns.len() == 4 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(turns.len(), 4);
    assert_eq!(turns[0]["route"], "minecraft");
    assert_eq!(turns[0]["reply"], "On it.");
    let web = &turns[1];
    assert_eq!(web["route"], "computer");
    assert_eq!(web["app_in_front"], "Minecraft");
    assert_eq!(web["text"], "Open the shop in Chrome");
    assert_eq!(web["outcome"], "done");
    assert_eq!(web["reply"], "The shop is open.");
    let steps: Vec<_> = web["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["step"].as_str().unwrap())
        .collect();
    assert_eq!(steps, ["context", "model", "tool", "model"]);
    // Which screen facts there were and their size, not what they said.
    assert_eq!(web["steps"][0]["attention"], json!({"app_in_front":7}));
    assert_eq!(web["steps"][2]["tool"], "browser.open");
    assert_eq!(web["steps"][2]["args"]["url"], "https://shop.example/");
}
