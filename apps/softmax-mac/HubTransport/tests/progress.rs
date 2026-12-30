use softmax_hub_link::conversation::{self, Message};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
};

fn progress(turn: &str) -> Message {
    serde_json::from_value(serde_json::json!({
        "type": "turn_progress", "turn_id": turn, "step": "searching"
    }))
    .unwrap()
}

#[tokio::test]
async fn v10_progress_does_not_interrupt_reply_or_connection() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let router = iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
            .alpns(vec![conversation::ALPN.to_vec()])
            .bind().await.unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_softmax-hub-link"))
            .stdin(Stdio::piped()).stdout(Stdio::piped())
            .kill_on_drop(true).spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        input.write_all(format!("{}\n", serde_json::json!({"key":"65".repeat(32)})).as_bytes()).await.unwrap();
        let ready: serde_json::Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        let device = ready["device"].as_str().unwrap().parse().unwrap();
        let server = router.clone();
        let serving = tokio::spawn(async move {
            let connection = loop {
                if let Ok(connection) = server.accept().await.unwrap().await { break connection; }
            };
            let (mut send, mut recv, version) = conversation::accept_versioned_with(
                &connection, device, &conversation::SUPPORTED_V10).await.unwrap();
            assert_eq!(version, 10);
            // Progress before a proactive opener must neither disconnect nor
            // claim the active slot. Also cover an ordinary user-initiated turn.
            for id in ["proactive", "requested"] {
                if id == "requested" {
                    assert!(matches!(conversation::read(&mut recv).await.unwrap(),
                        Some(Message::ConversationTurn { turn_id, .. }) if turn_id == id));
                }
                conversation::write(&mut send, &progress(id)).await.unwrap();
                conversation::write(&mut send, &Message::FaceMood {
                    turn_id: id.into(), name: "happy".into(), intensity: 800, duration_ms: 3000,
                }).await.unwrap();
                conversation::write(&mut send, &progress(id)).await.unwrap();
                conversation::write(&mut send, &Message::SpeechReply {
                    turn_id: id.into(), text: "Hello".into(), chunk: 0, final_chunk: false,
                }).await.unwrap();
                conversation::write(&mut send, &Message::SpeechAudio {
                    turn_id: id.into(), chunk: 0, seq: 0, pcm: "AAA=".into(),
                    final_audio: true, final_chunk: false,
                }).await.unwrap();
                conversation::write(&mut send, &Message::TurnDone { turn_id: id.into() }).await.unwrap();
                // Late advisory frames cannot resurrect a retired turn.
                conversation::write(&mut send, &progress(id)).await.unwrap();
            }
            let _ = conversation::read(&mut recv).await;
        });
        let pairing = serde_json::json!({"hub":router.id().to_string(), "addresses":router.addr().ip_addrs().map(|a| a.to_string()).collect::<Vec<_>>()});
        input.write_all(format!("{pairing}\n").as_bytes()).await.unwrap();
        let connected: serde_json::Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(connected["conversation_version"], 10);
        for id in ["proactive", "requested"] {
            if id == "requested" {
                let turn = serde_json::json!({"type":"conversation_turn", "turn_id":id, "text":"Hello", "source":"text"});
                input.write_all(format!("{turn}\n").as_bytes()).await.unwrap();
            }
            for kind in ["face_mood", "speech_reply", "speech_audio", "turn_done"] {
                let event: serde_json::Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
                assert_eq!(event["type"], kind, "progress must be consumed, not disconnect or reach the app");
                assert_eq!(event["turn_id"], id);
            }
        }
        input.write_all(b"{}\n").await.unwrap();
        let offline: serde_json::Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(offline["state"], "offline", "only explicit disconnect goes offline");
        serving.await.unwrap();
        router.close().await;
    }).await.unwrap();
}
