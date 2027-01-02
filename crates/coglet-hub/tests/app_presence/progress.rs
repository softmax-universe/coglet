//! Conversation v10 through the running host: steps of a turn without words, and
//! moods. An app that offers less gets none of it.
use super::hermetic::{request, response};
use coglet_hub::{
    Kernel,
    app_presence::{DEFAULT_TTS_ENDPOINT, Settings, clock, runtime::Runtime, socket},
    operator::socket::StateLock,
};
use coglet_proto::conversation::{
    self, Conversation, Message, OFFER_V9, OFFER_V10, ProgressStep, Source,
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Duration};
use tokio::{
    net::{TcpListener, UnixStream},
    time::timeout,
};

pub(super) async fn endpoint() -> Endpoint {
    Endpoint::builder(presets::Minimal)
        .alpns(vec![conversation::ALPN.to_vec()])
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
        .unwrap()
        .bind()
        .await
        .unwrap()
}
/// The next frame of a turn.
pub(super) async fn next(app: &mut Conversation) -> Message {
    timeout(Duration::from_secs(10), async {
        loop {
            match app.next().await.unwrap() {
                Message::PresenceUpdate { .. } | Message::PlacePresence { .. } => {}
                other => return other,
            }
        }
    })
    .await
    .unwrap()
}
pub(super) async fn say(app: &mut Conversation, turn: &str) {
    conversation::write(
        &mut app.send,
        &Message::ConversationTurn {
            text: "Show a card".into(),
            turn_id: turn.into(),
            source: Source::Text,
            focus_seq: None,
        },
    )
    .await
    .unwrap();
}
fn step(turn: &str, step: ProgressStep) -> Message {
    Message::TurnProgress {
        turn_id: turn.into(),
        step,
    }
}
async fn model(llm: &TcpListener, message: Value) {
    let (stream, _) = request(llm, "/v1/chat/completions").await;
    let body = json!({"choices":[{"message":message}]}).to_string();
    response(stream, "application/json", body.as_bytes()).await;
}
/// Answers a domain turn with two moods around two parts of one reply.
async fn domain_turn(game: &mut UnixStream) {
    let call = loop {
        let frame = socket::read(game).await.unwrap();
        if frame["kind"] == "conversation_turn" {
            break frame;
        }
    };
    let id = &call["id"];
    let mood = |name| json!({"kind":"mood","id":id,"mood":{"name":name,"intensity":500,"duration_ms":500}});
    for frame in [
        mood("curious"),
        json!({"kind":"speech","id":id,"text":"Looking.","final_chunk":false}),
        mood("wink"),
        json!({"kind":"speech","id":id,"text":"Done.","final_chunk":true}),
        json!({"kind":"done","id":id}),
    ] {
        socket::write(game, &frame).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_v10_app_sees_steps_and_moods_and_an_older_app_nothing_new() {
    let llm = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let llm_endpoint = format!("http://{}/v1/chat/completions", llm.local_addr().unwrap());
    // Keep the socket path short even in deeply nested worker checkouts.
    let root = tempfile::Builder::new()
        .prefix("progress-")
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
    let mut computer = UnixStream::connect(root_path.join("domains.sock"))
        .await
        .unwrap();
    socket::write(
        &mut computer,
        &json!({
            "kind":"register","domain":"computer","device":hub.id().to_string(),"match_rules":[],
            "catalog":[{"name":"overlay.card","parameters":{"type":"object","properties":{}}}]
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        socket::read(&mut computer).await.unwrap()["kind"],
        "registered"
    );
    let mut game = UnixStream::connect(root_path.join("domains.sock"))
        .await
        .unwrap();
    socket::write(
        &mut game,
        &json!({
            "kind":"register","domain":"minecraft","device":hub.id().to_string(),
            "match_rules":[{"app_bundle_id":"net.minecraft"}]
        }),
    )
    .await
    .unwrap();
    assert_eq!(socket::read(&mut game).await.unwrap()["kind"], "registered");
    let card = json!({"role":"assistant","content":null,"tool_calls":[
        {"id":"c","type":"function","function":{"name":"overlay_card","arguments":"{}"}}]});

    for (offer, shows) in [(&OFFER_V10, true), (&OFFER_V9, false)] {
        let addr = iroh::EndpointAddr::from_parts(
            hub.id(),
            hub.addr().ip_addrs().map(|a| iroh::TransportAddr::Ip(*a)),
        );
        let mut app = Conversation::connect_offering(&device, addr, offer)
            .await
            .unwrap();
        assert_eq!(app.version, if shows { 10 } else { 9 });
        conversation::write(&mut app.send, &Message::ReplyMode { audio: false })
            .await
            .unwrap();

        // A long tool turn, then one that is cancelled while its tool runs.
        for (turn, cancel) in [("long", false), ("cancelled", true)] {
            say(&mut app, turn).await;
            model(&llm, card.clone()).await;
            let call = socket::read(&mut computer).await.unwrap();
            assert_eq!(call["capability"], "overlay.card");
            if shows {
                assert_eq!(next(&mut app).await, step(turn, ProgressStep::Thinking));
                assert_eq!(next(&mut app).await, step(turn, ProgressStep::Working));
            }
            // No timer says anything while the step goes on.
            assert!(
                timeout(Duration::from_millis(700), next(&mut app))
                    .await
                    .is_err()
            );
            if cancel {
                conversation::write(
                    &mut app.send,
                    &Message::ConversationCancel {
                        turn_id: turn.into(),
                    },
                )
                .await
                .unwrap();
                let ended = Message::ConversationError {
                    turn_id: turn.into(),
                };
                assert_eq!(next(&mut app).await, ended);
                // The tool that was running ends late.
            }
            socket::write(
                &mut computer,
                &json!({"kind":"tool_result","id":call["id"],"result":{"displayed":true}}),
            )
            .await
            .unwrap();
            if cancel {
                assert!(
                    timeout(Duration::from_millis(700), next(&mut app))
                        .await
                        .is_err()
                );
                continue;
            }
            model(&llm, json!({"role":"assistant","content":"Shown."})).await;
            if shows {
                assert_eq!(next(&mut app).await, step(turn, ProgressStep::Thinking));
            }
            assert!(matches!(next(&mut app).await, Message::SpeechReply { .. }));
            assert!(matches!(next(&mut app).await, Message::TurnDone { .. }));
        }

        // Two moods in one reply of another coglet.
        conversation::write(
            &mut app.send,
            &Message::ForegroundChanged {
                seq: 1,
                app_bundle_id: "net.minecraft".into(),
                app_name: "Minecraft".into(),
                executable_name: "java".into(),
                process_tag: None,
            },
        )
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        say(&mut app, "moods").await;
        domain_turn(&mut game).await;
        let mut moods = Vec::new();
        let mut steps = Vec::new();
        loop {
            match next(&mut app).await {
                Message::FaceMood { name, .. } => moods.push(name),
                Message::TurnProgress { step, .. } => steps.push(step),
                Message::SpeechReply { .. } => {}
                Message::TurnDone { .. } => break,
                other => panic!("unexpected {other:?}"),
            }
        }
        if shows {
            assert_eq!(moods, ["curious", "wink"]);
            // Again after the first words, unless the last ones came within the rate limit.
            assert!(!steps.is_empty() && steps.iter().all(|s| *s == ProgressStep::Working));
        } else {
            assert_eq!(moods, ["thinking", "happy"]);
            assert!(steps.is_empty());
        }
        app.connection.close(0u32.into(), b"next app");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    accept.abort();
    runtime.shutdown().await;
    device.close().await;
}
