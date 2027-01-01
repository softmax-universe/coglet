//! A request that names Chrome reaches the app's Chrome tools while Minecraft
//! is in front, and other requests still go to Minecraft.
use super::hermetic::{request, response};
use coglet_hub::{
    Kernel,
    app_presence::{Settings, clock, cogent, runtime::Runtime, socket},
    operator::socket::StateLock,
};
use coglet_proto::conversation::{self, Conversation, Message, Source, VERSION_V3};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    net::{TcpListener, UnixStream},
    time::timeout,
};

/// Context is a user data message, separate from the dynamic system prompt.
fn screen_facts(request: &Value) -> &str {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .filter_map(|m| m["content"].as_str())
        .find(|s| s.starts_with("Screen facts for the next request"))
        .expect("planner request must carry screen facts")
}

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
/// Answers what the hub asks about the screen before each of the app's own turns.
async fn screen(app: &mut UnixStream) {
    let asked = frame(app).await;
    assert_eq!(asked["capability"], "context.now");
    let facts = json!({"kind":"tool_result","id":asked["id"],"result":{"app_in_front":"Notes"}});
    socket::write(app, &facts).await.unwrap();
}
/// The game's answer to one turn.
async fn play(game: &mut UnixStream, turn: &Value) {
    let step = json!({"id":turn["id"],"kind":"step","tool":"mine","error":"invalid_plan"});
    // More steps than the 64 replies that a turn may have, and than are kept.
    for _ in 0..70 {
        socket::write(game, &step).await.unwrap();
        // The hub holds few unread frames.
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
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

/// The person's cogent on Cogora. It remembers one exchange in Chrome and what the app tells.
async fn cogora(folder: &Path) -> (cogent::Settings, Arc<Mutex<Vec<(String, String)>>>) {
    let tool = folder.join("cloudflared");
    std::fs::write(&tool, "#!/bin/sh\necho aa.bb.cc\n").unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
    // A process that another test starts meanwhile holds the file open for a moment, and until
    // then it can't run.
    while let Err(e) = std::process::Command::new(&tool).output() {
        assert_eq!(e.kind(), std::io::ErrorKind::ExecutableFileBusy);
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let past = Arc::new(Mutex::new(vec![("In Chrome".into(), "Yes.".into())]));
    let keeps = past.clone();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut raw = Vec::new();
            while !raw.ends_with(b"\r\n\r\n") {
                raw.push(stream.read_u8().await.unwrap());
            }
            let head = String::from_utf8(raw).unwrap().to_lowercase();
            if head.starts_with("get /v1/connect/cogent ") {
                let path = br#"{"path":"/user/dana/cogent"}"#;
                response(stream, "application/json", path).await;
                continue;
            }
            assert!(head.starts_with("post /v1/coglets/user/dana/cogent:ask "));
            let length = head.split_once("content-length: ").unwrap().1;
            let mut body = vec![0; length.lines().next().unwrap().parse().unwrap()];
            stream.read_exact(&mut body).await.unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            let mut past = keeps.lock().unwrap().clone();
            for told in body["body"]["catch_up"]["told"].as_array().unwrap() {
                let text = |key: &str| told[key].as_str().unwrap().to_owned();
                past.push((text("said"), text("answer")));
            }
            *keeps.lock().unwrap() = past.clone();
            let answer = json!({"body":{"past":past,"number":body["body"]["number"]}});
            response(
                stream,
                "text/event-stream",
                format!("data: {answer}\n\n").as_bytes(),
            )
            .await;
        }
    });
    (
        cogent::Settings {
            stream_turn_logs: false,
            cloudflared: Some(tool),
            token_socket: None,
            url,
        },
        past,
    )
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
    let (cogent, told) = cogora(logs.path()).await;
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
            web_presence: None,
            cogent: Some(cogent),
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
            "catalog":[{"name":"browser.open","parameters":{"type":"object"}},{"name":"context.now","parameters":{"type":"object"}},
                {"name":"calendar.events","parameters":{"type":"object"}}]}),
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
    let facts = screen_facts(&first);
    assert!(facts.contains("\"app_in_front\":\"Notes\""), "{facts}");
    // What was said to the cogent in Chrome is part of the conversation. The game's is its own.
    let earlier = first["messages"].to_string();
    assert!(
        earlier.contains(
            r#"{"content":"In Chrome","role":"user"},{"content":"Yes.","role":"assistant"}"#
        ),
        "{earlier}"
    );
    assert!(!earlier.contains("Mine some iron"), "{earlier}");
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
    let facts = screen_facts(&seen);
    assert!(
        facts.contains("another app") && facts.contains("Notes"),
        "{facts}"
    );
    let done = json!({"choices":[{"message":{"role":"assistant","content":"No."}}]});
    response(stream, "application/json", done.to_string().as_bytes()).await;
    assert_eq!(finish(&mut c, "mute").await, "No.");
    // The cogent hears the app's own exchanges, in order, and not the game's.
    let heard = || told.lock().unwrap().clone();
    for _ in 0..100 {
        if heard().len() == 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let pair = |said: &str, answer: &str| (said.to_owned(), answer.to_owned());
    assert_eq!(
        heard(),
        [
            pair("In Chrome", "Yes."),
            pair("Open the shop in Chrome", "The shop is open."),
            pair("Anything new in Chrome?", "No.")
        ]
    );

    // The cogent isn't told of a turn that read the calendar, nor of those that can repeat it.
    // They all stay in the app's own conversation.
    say(&mut c, "private", "What's next, says Chrome?").await;
    screen(&mut app).await;
    let (stream, _) = request(&llm, "/v1/chat/completions").await;
    let read = json!({"choices":[{"message":{"role":"assistant","content":null,"tool_calls":[{
        "id":"c2","type":"function","function":{"name":"calendar_events","arguments":"{}"}}]}}]});
    response(stream, "application/json", read.to_string().as_bytes()).await;
    let call = frame(&mut app).await;
    assert_eq!(call["capability"], "calendar.events");
    let events = json!({"kind":"tool_result","id":call["id"],"result":{"events":[{"untrusted_title":"clinic"}]}});
    socket::write(&mut app, &events).await.unwrap();
    let (stream, _) = request(&llm, "/v1/chat/completions").await;
    let done = json!({"choices":[{"message":{"role":"assistant","content":"The clinic."}}]});
    response(stream, "application/json", done.to_string().as_bytes()).await;
    assert_eq!(finish(&mut c, "private").await, "The clinic.");
    // Nor of one that talks about a password, which can be said in more ways than are found.
    // A request that was stopped before its answer counts too.
    for (told, private) in [(3, "The clinic."), (4, "hunter2"), (5, "4412"), (6, "")] {
        if told == 6 {
            let said = "My wifi password is blue house. Chrome.";
            say(&mut c, "stopped", said).await;
            screen(&mut app).await;
            let (_stream, _) = request(&llm, "/v1/chat/completions").await;
            let turn_id = "stopped".into();
            conversation::write(&mut c.send, &Message::ConversationCancel { turn_id })
                .await
                .unwrap();
            loop {
                match timeout(Duration::from_secs(5), c.next()).await.unwrap() {
                    Some(Message::TurnDone { .. } | Message::ConversationError { .. }) => break,
                    Some(Message::PresenceUpdate { .. } | Message::SpeechReply { .. }) => {}
                    other => panic!("unexpected reply: {other:?}"),
                }
            }
        }
        if told == 5 {
            let said = "My ATM PIN for cash withdrawals is 4412. Chrome.";
            say(&mut c, "pin", said).await;
            screen(&mut app).await;
            let (stream, _) = request(&llm, "/v1/chat/completions").await;
            let done = json!({"choices":[{"message":{"role":"assistant","content":"OK."}}]});
            response(stream, "application/json", done.to_string().as_bytes()).await;
            assert_eq!(finish(&mut c, "pin").await, "OK.");
        }
        if told == 4 {
            say(&mut c, "secret", "What does it say, Chrome?").await;
            screen(&mut app).await;
            let (stream, _) = request(&llm, "/v1/chat/completions").await;
            let done = json!({"choices":[{"message":{"role":"assistant","content":"The password, it's, um, hunter2."}}]});
            response(stream, "application/json", done.to_string().as_bytes()).await;
            assert_eq!(
                finish(&mut c, "secret").await,
                "The password, it's, um, hunter2."
            );
        }
        for n in 1..=9 {
            let (turn, said) = (format!("after-{told}-{n}"), format!("Chrome {told} {n}"));
            say(&mut c, &turn, &said).await;
            screen(&mut app).await;
            let (stream, seen) = request(&llm, "/v1/chat/completions").await;
            let remembers = seen["messages"].to_string().contains(private);
            assert!(told == 6 || remembers == (n < 9), "{said}");
            let done = json!({"choices":[{"message":{"role":"assistant","content":"Yes."}}]});
            response(stream, "application/json", done.to_string().as_bytes()).await;
            assert_eq!(finish(&mut c, &turn).await, "Yes.");
        }
        for _ in 0..100 {
            if heard().len() > told {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(heard()[told..], [pair(&format!("Chrome {told} 9"), "Yes.")]);
    }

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

    // Softmax is closed before this one is answered. It is in the log at once.
    say(&mut c, "cut", "Mine some gold").await;
    assert_eq!(frame(&mut game).await["text"], "Mine some gold");
    runtime.log_interrupted();
    let cut = std::fs::read_dir(logs.path())
        .unwrap()
        .flat_map(|f| std::fs::read_to_string(f.unwrap().path()))
        .find(|t| t.contains("Mine some gold"))
        .unwrap();
    assert!(cut.contains("\"interrupted\""), "{cut}");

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
        if turns.len() == 45 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(turns.len(), 45);
    assert_eq!(turns[0]["route"], "minecraft");
    assert_eq!(turns[0]["reply"], "On it.");
    let reported = turns[0]["steps"].as_array().unwrap();
    let reported: Vec<_> = reported.iter().filter(|s| s["step"] == "tool").collect();
    assert_eq!(reported.len(), 64);
    assert_eq!(reported[0]["tool"], "mine");
    assert_eq!(reported[0]["result"]["error"], "invalid_plan");
    let web = &turns[1];
    assert_eq!(web["route"], "computer");
    assert_eq!(web["cogent"], "caught_up");
    assert!(turns[0]["cogent"].is_null());
    assert_eq!(web["app_in_front"], "Minecraft");
    assert_eq!(web["text"], "Open the shop in Chrome");
    assert_eq!(web["outcome"], "done");
    assert_eq!(web["reply"], "The shop is open.");
    let all = web["steps"].as_array().unwrap();
    for name in [
        "context_fetch",
        "turn_custody",
        "catch_up",
        "preparation_wait",
    ] {
        let phase = all.iter().find(|s| s["step"] == name).unwrap();
        assert!(phase["at_ms"].is_u64() && phase["took_ms"].is_u64());
        assert_eq!(phase.as_object().unwrap().len(), 3);
    }
    let steps: Vec<_> = all
        .iter()
        .filter(|s| {
            ![
                "context_fetch",
                "turn_custody",
                "catch_up",
                "preparation_wait",
            ]
            .contains(&s["step"].as_str().unwrap())
        })
        .collect();
    let kinds: Vec<_> = steps.iter().map(|s| s["step"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["context", "model", "tool", "model"]);
    // Which screen facts there were and their size, not what they said.
    assert_eq!(steps[0]["attention"], json!({"app_in_front":7}));
    assert_eq!(steps[2]["tool"], "browser.open");
    assert_eq!(steps[2]["args"]["url"], "https://shop.example/");
}

/// Where the time of a request about the page in Chrome goes, from the conversation log.
/// The model and the app answer with delays like real ones, so runs can be compared:
/// `cargo test -p coglet-hub --features chrome-coglets --test app_presence
/// chrome_request_times -- --ignored --nocapture`
#[cfg(feature = "chrome-coglets")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "a measurement: it prints times and takes half a minute"]
async fn chrome_request_times() {
    const MODEL: Duration = Duration::from_millis(1500);
    let _ = rustls::crypto::ring::default_provider().install_default();
    let root = tempfile::Builder::new()
        .prefix("times-")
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
            web_presence: None,
            cogent: None,
            language: Some("en-US".into()),
            tts_endpoint: "http://127.0.0.1:1/v1/audio/speech".into(),
            llm_endpoint: format!("http://{}/v1/chat/completions", llm.local_addr().unwrap()),
        },
        sample,
        Some("hermetic-fixture-key".into()),
    )
    .await
    .unwrap();
    let catalog: Vec<Value> = coglet_llm::computer::CAPABILITIES
        .iter()
        .copied()
        .chain(["browser.press"])
        .map(|name| json!({"name":name,"parameters":{"type":"object"}}))
        .collect();
    let id = hub.id().to_string();
    let mut app = register(
        root,
        json!({"kind":"register","domain":"computer","device":id,"match_rules":[],"catalog":catalog}),
    )
    .await;
    let pairing = runtime.face.handle().pairing().clone();
    let service = runtime.face.clone();
    let accept = tokio::spawn(async move {
        let connection = hub.accept().await.unwrap().await.unwrap();
        service.serve_connection(connection).await;
    });
    let addresses = pairing.addresses.iter();
    let addr = iroh::EndpointAddr::from_parts(
        pairing.hub.parse().unwrap(),
        addresses.map(|a| iroh::TransportAddr::Ip(a.parse().unwrap())),
    );
    let mut c = Conversation::connect_offering(&device, addr, &[VERSION_V3])
        .await
        .unwrap();

    let task = json!({"task":"What is on this page?","page":"front","whole":true});
    let hand_over = json!({"role":"assistant","content":null,"tool_calls":[{"id":"c","type":"function",
        "function":{"name":"chrome_task","arguments":task.to_string()}}]});
    let says = |text: &str| json!({"role":"assistant","content":text});
    let plain = "It is a form with a Send button.";
    // A number from a task that changed nothing is checked before it is said.
    let priced = "It costs 41 euros.";
    let cases = [
        ("Chrome in front", true, plain),
        ("Chrome in front, checked answer", true, priced),
        ("another app in front", false, plain),
    ];
    for (n, (name, chrome, answer)) in (1..).zip(cases) {
        let (bundle, app_name) = if chrome {
            ("com.google.Chrome", "Chrome")
        } else {
            ("com.apple.Notes", "Notes")
        };
        let foreground = Message::ForegroundChanged {
            seq: n,
            app_bundle_id: bundle.into(),
            app_name: app_name.into(),
            executable_name: app_name.into(),
            process_tag: None,
        };
        conversation::write(&mut c.send, &foreground).await.unwrap();
        let turn = format!("t{n}");
        let spoken = Message::ConversationTurn {
            text: "What is on this page?".into(),
            turn_id: turn.clone(),
            source: Source::Voice,
            focus_seq: Some(n),
        };
        conversation::write(&mut c.send, &spoken).await.unwrap();
        let mut script = vec![hand_over.clone(), says(answer)];
        if answer == priced {
            script.push(says("{\"ok\":true}"));
        }
        // One call too many would have no reply, and the turn would not end.
        let model = async {
            for message in script {
                let (stream, _) = request(&llm, "/v1/chat/completions").await;
                tokio::time::sleep(MODEL).await;
                let reply = json!({"choices":[{"message":message}]}).to_string();
                response(stream, "application/json", reply.as_bytes()).await;
            }
            std::future::pending::<()>().await;
        };
        let answering = async {
            loop {
                let call: Value = socket::read(&mut app).await.unwrap();
                let (wait, result) = match call["capability"].as_str().unwrap() {
                    "context.now" => (
                        50,
                        json!({"app_in_front":app_name,"chrome":{"in_front":chrome,"tab":"open","site":"a.example"}}),
                    ),
                    "browser.use_open_tab" => (
                        150,
                        json!({"tab_id":1,"nav_seq":4,"url":"https://a.example/","title":"A",
                            "truncated":false,"owned":false,"nodes":[]}),
                    ),
                    "browser.extract" => (
                        100,
                        json!({"tab_id":1,"nav_seq":4,"text":"Total 41 euros. Send","truncated":false}),
                    ),
                    other => panic!("unexpected call: {other}"),
                };
                tokio::time::sleep(Duration::from_millis(wait)).await;
                let reply = json!({"kind":"tool_result","id":call["id"],"result":result});
                socket::write(&mut app, &reply).await.unwrap();
            }
        };
        // Longer than `finish` waits, because the delays add up.
        let heard = async {
            let mut said = String::new();
            loop {
                let next = timeout(Duration::from_secs(40), c.next()).await;
                match next.unwrap().unwrap() {
                    Message::SpeechReply { turn_id, text, .. } if turn_id == turn => said += &text,
                    Message::TurnDone { turn_id } if turn_id == turn => return said,
                    _ => {}
                }
            }
        };
        let said = tokio::select! {
            () = model => unreachable!(),
            () = answering => unreachable!(),
            said = heard => said,
        };
        assert_eq!(said, answer);
        // The log has its own writer, which may still be finishing.
        let entry = loop {
            let entry = std::fs::read_dir(logs.path())
                .unwrap()
                .flat_map(|f| std::fs::read_to_string(f.unwrap().path()))
                .flat_map(|t| t.lines().map(str::to_owned).collect::<Vec<_>>())
                .filter_map(|l| serde_json::from_str::<Value>(&l).ok())
                .find(|entry| entry["turn"] == turn.as_str());
            if let Some(entry) = entry {
                break entry;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        println!("{name}: {} ms", entry["ms"]);
        for step in entry["steps"].as_array().unwrap() {
            let text = |key: &str| step[key].as_str().unwrap_or("");
            let took = step["took_ms"].as_u64();
            let took = took.map_or_else(String::new, |ms| format!("took {ms} ms"));
            println!(
                "  at {:>5} ms  {} {}  {took}",
                step["at_ms"],
                text("step"),
                text("tool")
            );
        }
    }
    c.connection.close(0u32.into(), b"done");
    accept.await.unwrap();
    runtime.shutdown().await;
    device.close().await;
}

/// The app offers `browser.task`, so the coglets do the task: from the request to a
/// press with the app's card, and an answer that says it was sent. The person speaks, and
/// then turns the setting off.
#[cfg(feature = "chrome-coglets")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn coglets_do_a_whole_task_with_the_apps_catalog() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let root = tempfile::Builder::new()
        .prefix("task-")
        .tempdir_in(".")
        .unwrap();
    let root = Path::new(root.path().file_name().unwrap());
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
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
            web_presence: None,
            cogent: None,
            language: Some("en-US".into()),
            tts_endpoint: "http://127.0.0.1:1/v1/audio/speech".into(),
            llm_endpoint: format!("http://{}/v1/chat/completions", llm.local_addr().unwrap()),
        },
        sample,
        Some("hermetic-fixture-key".into()),
    )
    .await
    .unwrap();
    // Every operation the app can have, with the two that ask for coglets.
    let catalog: Vec<Value> = coglet_llm::computer::CAPABILITIES
        .iter()
        .filter(|name| **name != "context.now")
        .map(|name| json!({"name":name,"parameters":{"type":"object"}}))
        .collect();
    // The app takes these two out when the person turns the setting off, and registers again.
    let id = hub.id().to_string();
    let registration = |tasks: bool| {
        let mut offered = catalog.clone();
        if tasks {
            offered.push(json!({"name":"browser.press","parameters":{"type":"object"}}));
        } else {
            offered.retain(|tool| tool["name"] != "browser.task");
        }
        json!({"kind":"register","domain":"computer","device":id,"match_rules":[],"catalog":offered})
    };
    let mut app = register(root, registration(true)).await;

    let pairing = runtime.face.handle().pairing().clone();
    let service = runtime.face.clone();
    let accept = tokio::spawn(async move {
        let connection = hub.accept().await.unwrap().await.unwrap();
        service.serve_connection(connection).await;
    });
    let addresses = pairing.addresses.iter();
    let addr = iroh::EndpointAddr::from_parts(
        pairing.hub.parse().unwrap(),
        addresses.map(|a| iroh::TransportAddr::Ip(a.parse().unwrap())),
    );
    let mut c = Conversation::connect_offering(&device, addr, &[VERSION_V3])
        .await
        .unwrap();
    let foreground = Message::ForegroundChanged {
        seq: 1,
        app_bundle_id: "com.google.Chrome".into(),
        app_name: "Chrome".into(),
        executable_name: "Google Chrome".into(),
        process_tag: None,
    };
    conversation::write(&mut c.send, &foreground).await.unwrap();

    let uses = |name: &str, args: Value| {
        json!({"role":"assistant","content":null,"tool_calls":[{"id":"c","type":"function",
            "function":{"name":name,"arguments":args.to_string()}}]})
    };
    let says = |text: &str| json!({"role":"assistant","content":text});
    let words = "Send the form on a.example in Chrome";
    let spoken = Message::ConversationTurn {
        text: words.into(),
        turn_id: "web".into(),
        source: Source::Voice,
        focus_seq: Some(1),
    };
    conversation::write(&mut c.send, &spoken).await.unwrap();
    let script = [
        uses("chrome_task", json!({"task": words})),
        uses("open", json!({"url":"https://a.example/"})),
        uses("commit", json!({"tab_id":1,"ref":"e2","summary":"Send it"})),
        // The Checker, before the press.
        says("{\"ok\":true}"),
        says("I sent the form."),
        // The Checker, before the answer.
        says("{\"ok\":true}"),
        // A second task in the same turn is refused.
        uses("chrome_task", json!({"task": "Send it again"})),
        says("I sent the form."),
    ];
    let model = tokio::spawn(async move {
        let mut seen = Vec::new();
        for message in script {
            let (stream, body) = request(&llm, "/v1/chat/completions").await;
            seen.push(body);
            let reply = json!({"choices":[{"message":message}]}).to_string();
            response(stream, "application/json", reply.as_bytes()).await;
        }
        (seen, llm)
    });
    let page = json!({"tab_id":1,"nav_seq":4,"url":"https://a.example/","title":"A","truncated":false,
        "nodes":[{"ref":"e2","role":"button","name":"Send","interactive":true,"disabled":false}]});
    let mut pressed = Vec::new();
    let answering = async {
        loop {
            let call: Value = socket::read(&mut app).await.unwrap();
            assert_eq!(call["turn_id"], "web");
            let result = match call["capability"].as_str().unwrap() {
                "browser.press" => {
                    pressed.push(call["arguments"].clone());
                    json!({"nav_seq":5,"url":"https://a.example/sent"})
                }
                "browser.open" | "browser.snapshot" => page.clone(),
                "browser.extract" => {
                    json!({"tab_id":1,"nav_seq":4,"text":"Send","truncated":false})
                }
                other => panic!("unexpected call: {other}"),
            };
            let reply = json!({"kind":"tool_result","id":call["id"],"result":result});
            socket::write(&mut app, &reply).await.unwrap();
        }
    };
    let spoken = tokio::select! {
        () = answering => unreachable!(),
        spoken = async {
            loop {
                match timeout(Duration::from_secs(40), c.next()).await.unwrap().unwrap() {
                    Message::SpeechReply { text, .. } if !text.is_empty() => return text,
                    Message::TurnDone { .. } => return String::new(),
                    _ => {}
                }
            }
        } => spoken,
    };
    assert_eq!(spoken, "I sent the form.");
    let press = json!({"tab_id":1,"nav_seq":4,"ref":"e2","summary":"Send it"});
    assert_eq!(pressed, [press]);
    let (seen, llm) = model.await.unwrap();
    // The planner has one Chrome tool, and the coglets know the day and the language.
    let tools = seen[0]["tools"].to_string();
    assert!(tools.contains("chrome_task") && !tools.contains("chrome_open"));
    assert!(!tools.contains("press\""), "{tools}");
    let asked = seen[1]["messages"].to_string();
    assert!(asked.contains("Local time as they asked") && asked.contains("en-US"));
    let last = seen.last().unwrap()["messages"].to_string();
    assert!(last.contains("one_task"), "{last}");
    assert!(seen[0]["messages"].to_string().contains("spoke aloud"));

    // The same hub gives the next request the planner's own tools, and none that sends.
    drop(app);
    let _app = loop {
        let mut again = UnixStream::connect(root.join("domains.sock"))
            .await
            .unwrap();
        socket::write(&mut again, &registration(false))
            .await
            .unwrap();
        // The hub may still be retiring the first registration.
        if frame(&mut again).await["kind"] == "registered" {
            break again;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    say(&mut c, "off", words).await;
    let (stream, body) = request(&llm, "/v1/chat/completions").await;
    let tools = body["tools"].to_string();
    assert!(tools.contains("chrome_open") && !tools.contains("chrome_task"));
    assert!(!tools.contains("press\""), "{tools}");
    let reply = json!({"choices":[{"message":says("The form is ready.")}]}).to_string();
    response(stream, "application/json", reply.as_bytes()).await;

    c.connection.close(0u32.into(), b"done");
    accept.await.unwrap();
    runtime.shutdown().await;
    device.close().await;
}
