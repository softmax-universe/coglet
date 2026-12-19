use coglet_hub::face_presence::*;
use coglet_llm::pcm_synthesizer::PcmSynthesizerConfig;
use coglet_proto::conversation::{
    self, Conversation, Message, Mood, Source, VERSION_V2, decode_base64,
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

async fn device() -> (Endpoint, SecretKey) {
    let key = SecretKey::generate();
    let ep = Endpoint::builder(presets::Minimal)
        .secret_key(key.clone())
        .transport_config(conversation::conversation_transport_config().unwrap())
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
        .unwrap()
        .bind()
        .await
        .unwrap();
    (ep, key)
}

/// Fixture TTS: every request streams `pieces` 4000-byte-ish PCM pieces with small gaps.
async fn tts_server(total: usize) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1/audio/speech", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                // Drain the request (headers + small JSON body).
                let mut sink = [0u8; 4096];
                let _ = tokio::time::timeout(Duration::from_millis(200), s.read(&mut sink)).await;
                let _ = s
                    .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: audio/pcm\r\n\r\n")
                    .await;
                let mut left = total;
                while left > 0 {
                    let n = left.min(1000);
                    let _ = s.write_all(format!("{n:x}\r\n").as_bytes()).await;
                    let _ = s.write_all(&vec![7u8; n]).await;
                    let _ = s.write_all(b"\r\n").await;
                    left -= n;
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                let _ = s.write_all(b"0\r\n\r\n").await;
            });
        }
    });
    url
}

fn tts(url: String) -> FaceTts {
    let mut c = PcmSynthesizerConfig::new(url, "fixture");
    c.first_sample_timeout = Duration::from_secs(2);
    FaceTts::new(c, Arc::new(|_| Ok("FIXTURE-KEY".to_owned()))).unwrap()
}

async fn host(
    dir: &std::path::Path,
    paired: iroh::EndpointId,
    tts: Option<FaceTts>,
) -> FacePresenceHost {
    FacePresenceHost::bind(FacePresenceConfig {
        secret_key: load_or_create_identity(&dir.join("identity")).unwrap(),
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        paired_device: paired,
        store_path: dir.join("presence.db"),
        face_coglet: DEFAULT_FACE_COGLET_ID.to_owned(),
        tts,
    })
    .await
    .unwrap()
}

async fn connect(ep: &Endpoint, host: &FacePresenceHost, offer: &[u32]) -> Conversation {
    let addr = iroh::EndpointAddr::from_parts(
        host.endpoint().id(),
        host.endpoint()
            .addr()
            .ip_addrs()
            .map(|a| iroh::TransportAddr::Ip(*a)),
    );
    Conversation::connect_offering(ep, addr, offer)
        .await
        .unwrap()
}
async fn wait_present(h: &FaceHandle, want: bool) {
    for _ in 0..100 {
        if h.is_face_present() == want {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("face_present never became {want}");
}

#[tokio::test]
async fn identity_is_private_and_stable() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let a = load_or_create_identity(&dir.path().join("id")).unwrap();
    let b = load_or_create_identity(&dir.path().join("id")).unwrap();
    assert_eq!(a.public(), b.public());
    let mode = std::fs::metadata(dir.path().join("id"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[tokio::test]
async fn presence_follows_connection_and_probe_streams_pcm() {
    let dir = tempfile::tempdir().unwrap();
    let (dev, key) = device().await;
    let host = host(
        dir.path(),
        key.public(),
        Some(tts(tts_server(12_000).await)),
    )
    .await;
    let handle = host.handle();
    assert!(!handle.is_face_present());
    assert!(matches!(
        handle.probe_tts("hello").await,
        Err(FacePresenceError::NotPresent)
    ));
    assert!(!handle.speak("t", "x", true).await.unwrap());

    let mut conv = connect(&dev, &host, &conversation::OFFER).await;
    assert_eq!(conv.version, VERSION_V2);
    wait_present(&handle, true).await;
    let snap = handle.presence_snapshot();
    assert!(snap.face_present && snap.revision > 0);

    let probe = tokio::spawn({
        let h = handle.clone();
        async move { h.probe_tts("hello there").await }
    });
    let (mut pcm, mut seqs, mut last_final) = (0usize, vec![], false);
    let turn = loop {
        match tokio::time::timeout(Duration::from_secs(5), conv.next())
            .await
            .unwrap()
            .unwrap()
        {
            Message::SpeechAudio {
                turn_id,
                chunk,
                seq,
                pcm: b64,
                final_audio,
                final_chunk,
            } => {
                assert_eq!(chunk, 0);
                let bytes = decode_base64(&b64).unwrap();
                assert!(bytes.len().is_multiple_of(2) && bytes.len() <= 4800);
                pcm += bytes.len();
                seqs.push(seq);
                last_final = final_audio && final_chunk;
                let _ = turn_id;
            }
            Message::TurnDone { turn_id } => break turn_id,
            other => panic!("unexpected {other:?}"),
        }
    };
    assert!(last_final);
    assert_eq!(pcm, 12_000);
    assert_eq!(seqs, (0..seqs.len() as u32).collect::<Vec<_>>());
    let receipt = probe.await.unwrap().unwrap();
    assert_eq!(receipt.turn_id, turn);
    assert_eq!(receipt.pcm_bytes, 12_000);
    assert_eq!(receipt.negotiated_version, VERSION_V2);
    assert!(!receipt.fallback_text);

    // Inbound turn reaches the host runtime.
    conversation::write(
        &mut conv.send,
        &Message::ConversationTurn {
            text: "hi".into(),
            turn_id: "11111111-1111-4111-8111-111111111111".into(),
            source: Source::Text,
        },
    )
    .await
    .unwrap();

    // Disconnect clears presence and removes the durable member state.
    drop(conv);
    wait_present(&handle, false).await;
    host.close().await;
}

#[tokio::test]
async fn busy_device_rejects_probe_and_v1_falls_back_to_text() {
    let dir = tempfile::tempdir().unwrap();
    let (dev, key) = device().await;
    let host = host(dir.path(), key.public(), Some(tts(tts_server(4_000).await))).await;
    let handle = host.handle();
    let mut conv = connect(&dev, &host, &[conversation::VERSION_V1]).await;
    wait_present(&handle, true).await;
    // v1 peers get text, never audio.
    let h = handle.clone();
    let probe = tokio::spawn(async move { h.probe_tts("hi v1").await });
    let id = match conv.next().await.unwrap() {
        Message::SpeechReply {
            turn_id,
            text,
            final_chunk,
            ..
        } => {
            assert_eq!(text, "hi v1");
            assert!(final_chunk);
            turn_id
        }
        other => panic!("{other:?}"),
    };
    assert!(matches!(
        conv.next().await.unwrap(),
        Message::TurnDone { .. }
    ));
    // Busy client cancels immediately after TurnDone.
    conversation::write(&mut conv.send, &Message::ConversationCancel { turn_id: id })
        .await
        .unwrap();
    assert!(matches!(probe.await.unwrap(), Err(FacePresenceError::Busy)));

    // Speak/mood/finish for a normal turn.
    let tid = "22222222-2222-4222-8222-222222222222";
    assert!(
        handle
            .mood(
                tid,
                Mood {
                    name: "happy".into(),
                    intensity: 500,
                    duration_ms: 500
                }
            )
            .await
            .unwrap()
    );
    assert!(handle.speak(tid, "ok", true).await.unwrap());
    assert!(handle.finish_turn(tid).await.unwrap());
    let mut kinds = vec![];
    for _ in 0..3 {
        kinds.push(match conv.next().await.unwrap() {
            Message::FaceMood { .. } => "mood",
            Message::SpeechReply { .. } => "reply",
            Message::TurnDone { .. } => "done",
            _ => "other",
        });
    }
    assert_eq!(kinds, ["mood", "reply", "done"]);
    drop(conv);
    wait_present(&handle, false).await;
    host.close().await;
}

#[tokio::test]
async fn reconnect_supersedes_without_clearing_presence() {
    let dir = tempfile::tempdir().unwrap();
    let (dev, key) = device().await;
    let host = host(dir.path(), key.public(), None).await;
    let handle = host.handle();
    let first = connect(&dev, &host, &conversation::OFFER).await;
    wait_present(&handle, true).await;
    let second = connect(&dev, &host, &conversation::OFFER).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        handle.is_face_present(),
        "old session cleanup must be fenced"
    );
    drop(first);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(handle.is_face_present());
    drop(second);
    wait_present(&handle, false).await;
    // Many reconnects never wedge the local outbox.
    for _ in 0..3 {
        let c = connect(&dev, &host, &conversation::OFFER).await;
        wait_present(&handle, true).await;
        drop(c);
        wait_present(&handle, false).await;
    }
    host.close().await;
}

#[tokio::test]
async fn unpaired_device_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (_, paired) = device().await;
    let (stranger, _) = device().await;
    let host = host(dir.path(), paired.public(), None).await;
    let addr = iroh::EndpointAddr::from_parts(
        host.endpoint().id(),
        host.endpoint()
            .addr()
            .ip_addrs()
            .map(|a| iroh::TransportAddr::Ip(*a)),
    );
    let _ = Conversation::connect_offering(&stranger, addr, &conversation::OFFER).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!host.handle().is_face_present());
    host.close().await;
}
