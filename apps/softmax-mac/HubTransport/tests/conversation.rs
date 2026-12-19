use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use softmax_hub_link::conversation::{self, Conversation, Message, Source};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
};

async fn endpoint() -> Endpoint {
    Endpoint::builder(presets::Minimal)
        .alpns(vec![conversation::ALPN.to_vec()])
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
        .unwrap()
        .bind()
        .await
        .unwrap()
}
async fn event(lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>) -> Value {
    serde_json::from_str(
        &tokio::time::timeout(Duration::from_secs(25), lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
    )
    .unwrap()
}
#[tokio::test]
async fn helper_roundtrip_voice_text_chunks_mood_cancel_disconnect_no_replay() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let router = endpoint().await;
        let mut child = Command::new(env!("CARGO_BIN_EXE_softmax-hub-link"))
            .stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        input.write_all(format!("{}\n", json!({"key":"63".repeat(32)})).as_bytes()).await.unwrap();
        let ready = event(&mut lines).await;
        let device = ready["device"].as_str().unwrap().parse().unwrap();
        let server = router.clone();
        let serving = tokio::spawn(async move {
            for round in 0..2 {
                let connection = loop {
                    if let Ok(connection) = server.accept().await.unwrap().await { break connection; }
                };
                let (mut send, mut recv, _) = conversation::accept_versioned_with(&connection, device, &conversation::OFFER_V3).await.unwrap();
                let turn = conversation::read(&mut recv).await.unwrap();
                let id = format!("turn-{round}");
                assert_eq!(turn, Message::ConversationTurn { text: "hello".into(), turn_id: id.clone(), source: if round == 0 { Source::Voice } else { Source::Text }, focus_seq: None });
                conversation::write(&mut send, &Message::FaceMood { turn_id:id.clone(), name:"happy".into(), intensity:800, duration_ms:1000 }).await.unwrap();
                for chunk in 0..2 {
                    conversation::write(&mut send, &Message::SpeechReply { turn_id:id.clone(), text:"hello back".into(), chunk, final_chunk:chunk == 1 }).await.unwrap();
                }
                assert_eq!(conversation::read(&mut recv).await.unwrap(), Message::ConversationCancel { turn_id:id.clone() });
                // A late native/backend reply cannot escape the cancelled turn.
                conversation::write(&mut send, &Message::SpeechReply { turn_id:id, text:"late".into(), chunk:2, final_chunk:true }).await.unwrap();
                connection.close(0u32.into(), b"test drop");
            }
        });
        let pairing = json!({"hub":router.id().to_string(), "addresses":router.addr().ip_addrs().map(|a| a.to_string()).collect::<Vec<_>>()});
        for round in 0..2 {
            input.write_all(format!("{pairing}\n").as_bytes()).await.unwrap();
            let connected = event(&mut lines).await;
            assert_eq!(connected["state"], "connected"); assert_eq!(connected["conversation_version"], 3);
            let id = format!("turn-{round}");
            input.write_all(format!("{}\n", json!({"type":"conversation_turn","text":"hello","turn_id":id,"source":if round == 0 { "voice" } else { "text" }})).as_bytes()).await.unwrap();
            let mood = event(&mut lines).await;
            assert_eq!(mood["type"], "face_mood"); assert_eq!(mood["turn_id"], id);
            for chunk in 0..2 {
                let speech = event(&mut lines).await;
                assert_eq!(speech["type"], "speech_reply"); assert_eq!(speech["chunk"], chunk);
                assert_eq!(speech["final_chunk"], chunk == 1);
            }
            input.write_all(format!("{}\n", json!({"type":"conversation_cancel","turn_id":id})).as_bytes()).await.unwrap();
            assert_eq!(event(&mut lines).await["state"], "offline");
            // Deliberately send while offline. The next connection must receive
            // only the NEW turn, which the server asserts above.
            input.write_all(b"{\"type\":\"conversation_turn\",\"turn_id\":\"offline\",\"text\":\"never replay\",\"source\":\"text\"}\n").await.unwrap();
        }
        serving.await.unwrap(); drop(input);
        assert!(child.wait().await.unwrap().success()); router.close().await;
    }).await.unwrap();
}

#[tokio::test]
async fn negotiation_pin_and_bounds_fail_closed() {
    let router = endpoint().await;
    let device = endpoint().await;
    let server = router.clone();
    let pin = SecretKey::generate().public();
    let accepting = tokio::spawn(async move {
        let c = server.accept().await.unwrap().await.unwrap();
        assert!(conversation::accept(&c, pin).await.is_err());
        c.close(1u32.into(), b"unpaired");
    });
    assert!(Conversation::connect(&device, router.addr()).await.is_err());
    accepting.await.unwrap();
    let (mut writer, mut reader) = tokio::io::duplex(16);
    writer.write_u32(16385).await.unwrap();
    assert!(conversation::read(&mut reader).await.is_err());
    device.close().await;
    router.close().await;
}

#[tokio::test]
async fn unsupported_version_is_refused_before_turn() {
    let router = endpoint().await;
    let device = endpoint().await;
    let server = router.clone();
    let pin = device.id();
    let accepting = tokio::spawn(async move {
        let c = server.accept().await.unwrap().await.unwrap();
        assert!(conversation::accept(&c, pin).await.is_err());
        c.close(1u32.into(), b"unsupported");
    });
    let c = device
        .connect(router.addr(), conversation::ALPN)
        .await
        .unwrap();
    let (mut send, mut recv) = c.open_bi().await.unwrap();
    conversation::write(&mut send, &Message::Hello { versions: vec![99] })
        .await
        .unwrap();
    assert!(conversation::read(&mut recv).await.is_err());
    accepting.await.unwrap();
    device.close().await;
    router.close().await;
}
