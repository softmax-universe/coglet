use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use softmax_hub_link::{
    companion,
    conversation::{self, Conversation, Message, Source},
};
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
                let (mut send, mut recv) = conversation::accept(&connection, device).await.unwrap();
                let turn = conversation::read(&mut recv).await.unwrap();
                let id = format!("turn-{round}");
                assert_eq!(turn, Message::ConversationTurn { text: "hello".into(), turn_id: id.clone(), source: if round == 0 { Source::Voice } else { Source::Text } });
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
            assert_eq!(connected["state"], "connected"); assert_eq!(connected["conversation_version"], 1);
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
    for url in [
        "http://localhost:80",
        "http://192.168.1.1:80",
        "https://127.0.0.1:80",
        "http://127.0.0.1:80/path",
        "http://127.0.0.1:0",
    ] {
        assert!(companion::loopback_url(url).is_err(), "{url}");
    }
    assert_eq!(
        companion::loopback_url("http://[::1]:8080").unwrap(),
        "http://[::1]:8080"
    );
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

#[tokio::test]
async fn companion_rejects_get_and_post_redirects_without_following_or_emitting_speech() {
    use tokio::io::AsyncReadExt;
    tokio::time::timeout(Duration::from_secs(20), async {
        for redirect_get in [true, false] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let http = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") { head.push(stream.read_u8().await.unwrap()); }
                assert!(head.starts_with(b"GET /api/stream?"));
                let redirect = b"HTTP/1.1 307 Temporary Redirect\r\nLocation: /redirected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                if redirect_get {
                    stream.write_all(redirect).await.unwrap();
                } else {
                    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n").await.unwrap();
                    let (mut chat, _) = listener.accept().await.unwrap();
                    head.clear();
                    while !head.ends_with(b"\r\n\r\n") { head.push(chat.read_u8().await.unwrap()); }
                    assert!(head.starts_with(b"POST /api/chat "));
                    let head = String::from_utf8(head).unwrap();
                    let length: usize = head.lines().find_map(|line| line.to_lowercase().strip_prefix("content-length:").map(|value| value.trim().parse().unwrap())).unwrap();
                    let mut body = vec![0; length]; chat.read_exact(&mut body).await.unwrap();
                    chat.write_all(redirect).await.unwrap();
                    let speech = Message::SpeechReply { turn_id: "redirect".into(), text: "must not play".into(), chunk: 0, final_chunk: true };
                    let line = format!("data: {}\n\n", serde_json::to_string(&speech).unwrap());
                    stream.write_all(line.as_bytes()).await.ok();
                }
                assert!(tokio::time::timeout(Duration::from_millis(250), listener.accept()).await.is_err(), "redirect or GET refusal must not initiate another HTTP request");
            });
            let router = endpoint().await;
            let device = endpoint().await;
            let server = router.clone();
            let pin = device.id();
            let serving = tokio::spawn(async move {
                let connection = server.accept().await.unwrap().await.unwrap();
                let _ = companion::serve(connection, pin, &base).await;
            });
            let mut connection = Conversation::connect(&device, router.addr()).await.unwrap();
            conversation::write(&mut connection.send, &Message::ConversationTurn {
                turn_id: "redirect".into(), text: "question".into(), source: Source::Text,
            }).await.unwrap();
            assert_eq!(connection.next().await, Some(Message::ConversationError { turn_id: "redirect".into() }));
            http.await.unwrap();
            drop(connection); device.close().await; router.close().await; serving.abort();
        }
    }).await.unwrap();
}

#[tokio::test]
async fn bridge_command_pairing_and_real_http_companion_roundtrip() {
    use tokio::io::AsyncReadExt;
    tokio::time::timeout(Duration::from_secs(20), async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (posted, wait_post) = tokio::sync::oneshot::channel();
        let http = tokio::spawn(async move {
            // Stream subscription precedes POST; headers must flush immediately.
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") { request.push(stream.read_u8().await.unwrap()); }
            assert!(String::from_utf8(request).unwrap().starts_with("GET /api/stream?turn_id=http-turn "));
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").await.unwrap();
            let (mut chat, _) = listener.accept().await.unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") { head.push(chat.read_u8().await.unwrap()); }
            let head = String::from_utf8(head).unwrap();
            assert!(head.starts_with("POST /api/chat "));
            let length: usize = head.lines().find_map(|line| line.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap())).unwrap();
            let mut body = vec![0; length]; chat.read_exact(&mut body).await.unwrap();
            assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), json!({"text":"question", "turn_id":"http-turn", "source":"text"}));
            posted.send(()).unwrap();
            chat.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n").await.unwrap();
            for message in [
                Message::FaceMood { turn_id:"http-turn".into(), name:"happy".into(), intensity:600, duration_ms:500 },
                Message::SpeechReply { turn_id:"http-turn".into(), text:"answer".into(), chunk:0, final_chunk:true },
            ] {
                let line = format!("data: {}\n\n", serde_json::to_string(&message).unwrap());
                // Exercise fragmented SSE lines across HTTP chunks.
                for fragment in line.as_bytes().chunks(7) { stream.write_all(fragment).await.unwrap(); }
            }
        });
        let device = endpoint().await;
        let mut child = Command::new(env!("CARGO_BIN_EXE_softmax-conversation-bridge"))
            .args([device.id().to_string(), format!("http://{address}")])
            .stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let pairing = event(&mut lines).await;
        assert_eq!(pairing["name"], "Local companion");
        assert_eq!(pairing["device"], device.id().to_string());
        let mut address = iroh::EndpointAddr::new(pairing["hub"].as_str().unwrap().parse().unwrap());
        for ip in pairing["addresses"].as_array().unwrap() { address = address.with_ip_addr(ip.as_str().unwrap().parse::<std::net::SocketAddr>().unwrap()); }
        let mut connection = Conversation::connect(&device, address).await.unwrap();
        conversation::write(&mut connection.send, &Message::ConversationTurn { text:"question".into(), turn_id:"http-turn".into(), source:Source::Text }).await.unwrap();
        wait_post.await.unwrap();
        assert!(matches!(connection.next().await, Some(Message::FaceMood { intensity:600, .. })));
        assert_eq!(connection.next().await, Some(Message::SpeechReply { turn_id:"http-turn".into(), text:"answer".into(), chunk:0, final_chunk:true }));
        http.await.unwrap(); drop(connection); device.close().await; child.kill().await.unwrap();
    }).await.unwrap();
}
#[tokio::test]
async fn v2_negotiation_audio_and_v1_fence() {
    for version in [1, 2] {
        let router = endpoint().await;
        let device = endpoint().await;
        let server = router.clone();
        let pin = device.id();
        let serving = tokio::spawn(async move {
            let c = server.accept().await.unwrap().await.unwrap();
            let (mut send, mut recv, selected) =
                conversation::accept_versioned(&c, pin).await.unwrap();
            assert_eq!(selected, version);
            conversation::read(&mut recv).await.unwrap();
            conversation::write(
                &mut send,
                &Message::SpeechAudio {
                    turn_id: "audio".into(),
                    chunk: 0,
                    seq: 0,
                    pcm: "AAA=".into(),
                    final_audio: true,
                    final_chunk: false,
                },
            )
            .await
            .unwrap();
            conversation::write(
                &mut send,
                &Message::TurnDone {
                    turn_id: "audio".into(),
                },
            )
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        });
        let mut c = Conversation::connect_offering(
            &device,
            router.addr(),
            if version == 1 {
                &[1]
            } else {
                &conversation::OFFER
            },
        )
        .await
        .unwrap();
        assert_eq!(c.version, version);
        conversation::write(
            &mut c.send,
            &Message::ConversationTurn {
                turn_id: "audio".into(),
                text: "hi".into(),
                source: Source::Text,
            },
        )
        .await
        .unwrap();
        if version == 1 {
            assert_eq!(c.next().await, None);
        } else {
            assert!(matches!(
                c.next().await,
                Some(Message::SpeechAudio { seq: 0, .. })
            ));
            assert_eq!(
                c.next().await,
                Some(Message::TurnDone {
                    turn_id: "audio".into()
                })
            );
        }
        serving.await.unwrap();
        device.close().await;
        router.close().await;
    }
}

#[tokio::test]
async fn pcm_streams_before_eof_and_falls_back_without_replay() {
    use tokio::io::AsyncReadExt;
    tokio::time::timeout(Duration::from_secs(20), async {
        // Header gating, 503, wrong MIME and empty EOF retain text synthesis.
        for mode in ["pcm", "503", "mime", "empty", "no-header", "odd", "truncated"] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let (release, until_audio) = tokio::sync::oneshot::channel();
            let http = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") { head.push(stream.read_u8().await.unwrap()); }
                assert!(String::from_utf8(head).unwrap().contains("x-softmax-conversation-version: 2"));
                let header = if mode == "no-header" { "" } else { "x-softmax-tts: pcm\r\n" };
                stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n{header}Connection: close\r\n\r\n").as_bytes()).await.unwrap();
                let (mut chat, _) = listener.accept().await.unwrap();
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") { head.push(chat.read_u8().await.unwrap()); }
                let head = String::from_utf8(head).unwrap();
                let n: usize = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap())).unwrap();
                chat.read_exact(&mut vec![0; n]).await.unwrap();
                chat.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n").await.unwrap();
                let speech = Message::SpeechReply { turn_id: "pcm".into(), text: "answer".into(), chunk: 0, final_chunk: false };
                stream.write_all(format!("data: {}\n\n", serde_json::to_string(&speech).unwrap()).as_bytes()).await.unwrap();
                if mode != "no-header" {
                    let (mut tts, _) = listener.accept().await.unwrap();
                    let mut head = Vec::new();
                    while !head.ends_with(b"\r\n\r\n") { head.push(tts.read_u8().await.unwrap()); }
                    let head = String::from_utf8(head).unwrap();
                    assert!(head.starts_with("POST /api/voice/tts "));
                    let n: usize = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap())).unwrap();
                    let mut body = vec![0; n]; tts.read_exact(&mut body).await.unwrap();
                    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), json!({"text":"answer","format":"pcm"}));
                    let status = if mode == "503" { "503 Unavailable" } else { "200 OK" };
                    let mime = if mode == "mime" { "audio/wav" } else { "audio/pcm" };
                    tts.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
                    if matches!(mode, "pcm" | "odd" | "truncated") {
                        tts.write_all(b"960\r\n").await.unwrap();
                        tts.write_all(&vec![0; 2400]).await.unwrap();
                        tts.write_all(b"\r\n").await.unwrap();
                        // EOF is impossible until the peer observes the first slice.
                        until_audio.await.unwrap();
                        if mode == "odd" { tts.write_all(b"1\r\nx\r\n").await.unwrap(); }
                    }
                    if mode != "truncated" { tts.write_all(b"0\r\n\r\n").await.ok(); }
                }
                stream.write_all(b"data: {\"type\":\"turn_done\",\"turn_id\":\"pcm\"}\n\n").await.ok();
            });
            let router = endpoint().await; let device = endpoint().await;
            let server = router.clone(); let pin = device.id();
            let serving = tokio::spawn(async move {
                let c = server.accept().await.unwrap().await.unwrap();
                companion::serve(c, pin, &base).await.ok();
            });
            let mut c = Conversation::connect_offering(&device, router.addr(), &conversation::OFFER).await.unwrap();
            conversation::write(&mut c.send, &Message::ConversationTurn { turn_id: "pcm".into(), text: "question".into(), source: Source::Text }).await.unwrap();
            if matches!(mode, "pcm" | "odd" | "truncated") {
                let Some(Message::SpeechAudio { pcm, seq: 0, final_audio: false, final_chunk: false, .. }) = c.next().await else { panic!("missing pre-EOF audio for {mode}") };
                assert_eq!(pcm, "A".repeat(3200)); release.send(()).unwrap();
                if mode == "pcm" { assert!(matches!(c.next().await, Some(Message::SpeechAudio { seq: 1, final_audio: true, .. }))); }
                else { assert!(matches!(c.next().await, Some(Message::ConversationError { .. }))); }
            } else {
                drop(release);
                assert!(matches!(c.next().await, Some(Message::SpeechReply { .. })));
            }
            if !matches!(mode, "odd" | "truncated") { assert!(matches!(c.next().await, Some(Message::TurnDone { .. }))); }
            http.await.unwrap(); drop(c); serving.abort(); device.close().await; router.close().await;
        }
    }).await.unwrap();
}
