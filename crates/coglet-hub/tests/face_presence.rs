use coglet_hub::face_presence::*;
use coglet_llm::pcm_synthesizer::PcmSynthesizerConfig;
use coglet_proto::conversation::{
    self, Conversation, Message, Mood, PresenceBadge, Source, VERSION_V2, VERSION_V3, decode_base64,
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
            focus_seq: None,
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
async fn queued_turn_keeps_origin_generation_and_cancelled_reply_cannot_finish() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let dir = tempfile::tempdir().unwrap();
        let (dev, key) = device().await;
        let mut host = host(dir.path(), key.public(), None).await;
        let mut inbound = host.take_inbound().unwrap();
        let handle = host.handle();
        let mut first = connect(&dev, &host, &conversation::OFFER).await;
        wait_present(&handle, true).await;
        let origin = handle.generation();
        let tid = "33333333-3333-4333-8333-333333333333";
        conversation::write(&mut first.send, &Message::ConversationTurn {
            turn_id: tid.into(), text: "old turn".into(), source: Source::Text, focus_seq: None,
        }).await.unwrap();
        let queued = inbound.recv().await.unwrap();
        assert!(matches!(queued, FaceInbound::Turn { generation, .. } if generation == origin));
        // Superseding without a false presence snapshot must invalidate old queued work.
        let mut second = connect(&dev, &host, &conversation::OFFER).await;
        while handle.generation() == origin { tokio::task::yield_now().await; }
        assert!(matches!(queued, FaceInbound::Turn { generation, .. } if generation != handle.generation()));
        assert!(handle.speak(tid, "reply", true).await.unwrap());
        assert!(matches!(second.next().await.unwrap(), Message::SpeechReply { .. }));
        conversation::write(&mut second.send, &Message::ConversationCancel { turn_id: tid.into() }).await.unwrap();
        assert!(matches!(inbound.recv().await.unwrap(), FaceInbound::Cancel { .. }));
        // The reader's flag, not runtime processing of Cancel, decides completion.
        assert!(!handle.finish_turn(tid).await.unwrap());
        drop(first);
        drop(second);
        host.close().await;
    }).await.unwrap();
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

#[tokio::test]
async fn v3_foreground_forwarded_and_presence_replayed_only_to_v3() {
    let dir = tempfile::tempdir().unwrap();
    let (dev, key) = device().await;
    let mut host = FacePresenceHost::bind_with_versions(
        FacePresenceConfig {
            secret_key: load_or_create_identity(&dir.path().join("identity")).unwrap(),
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            paired_device: key.public(),
            store_path: dir.path().join("presence.db"),
            face_coglet: DEFAULT_FACE_COGLET_ID.to_owned(),
            tts: None,
        },
        &conversation::OFFER_V3,
    )
    .await
    .unwrap();
    let mut inbound = host.take_inbound().unwrap();
    let handle = host.handle();
    let badge = || {
        Some(PresenceBadge {
            symbol: "SF".into(),
            label: "Safari".into(),
        })
    };
    // No face yet: remembered, not delivered.
    assert!(
        !handle
            .send_presence_update(1, "safari", badge())
            .await
            .unwrap()
    );
    assert!(
        handle
            .send_presence_update(2, "bad app", None)
            .await
            .is_err()
    );

    // A v2 session never sees v3 frames and a v2 peer cannot send them.
    let mut v2 = connect(&dev, &host, &conversation::OFFER).await;
    assert_eq!(v2.version, VERSION_V2);
    wait_present(&handle, true).await;
    assert!(
        !handle
            .send_presence_update(2, "safari", badge())
            .await
            .unwrap()
    );
    conversation::write(
        &mut v2.send,
        &Message::ForegroundChanged {
            seq: 1,
            app_bundle_id: "a".into(),
            app_name: "a".into(),
            executable_name: "a".into(),
            process_tag: None,
        },
    )
    .await
    .unwrap();
    drop(v2);
    wait_present(&handle, false).await;

    // A v3 session gets the latest update replayed on attach.
    let mut v3 = connect(&dev, &host, &conversation::OFFER_V3).await;
    assert_eq!(v3.version, VERSION_V3);
    let replay = tokio::time::timeout(Duration::from_secs(5), v3.next())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        replay,
        Message::PresenceUpdate {
            revision: 2,
            active_app: "safari".into(),
            badge: badge(),
            pending_updates: vec![],
        }
    );
    // Stale revisions never regress the remembered update.
    assert!(!handle.send_presence_update(1, "old", None).await.unwrap());
    assert!(handle.send_presence_update(3, "notes", None).await.unwrap());
    assert!(matches!(
        v3.next().await.unwrap(),
        Message::PresenceUpdate { revision: 3, .. }
    ));

    conversation::write(
        &mut v3.send,
        &Message::ForegroundChanged {
            seq: 9,
            app_bundle_id: "com.apple.Notes".into(),
            app_name: "Notes".into(),
            executable_name: "Notes".into(),
            process_tag: Some("t".into()),
        },
    )
    .await
    .unwrap();
    conversation::write(
        &mut v3.send,
        &Message::ConversationTurn {
            text: "hi".into(),
            turn_id: "33333333-3333-4333-8333-333333333333".into(),
            source: Source::Text,
            focus_seq: Some(9),
        },
    )
    .await
    .unwrap();
    match tokio::time::timeout(Duration::from_secs(5), inbound.recv())
        .await
        .unwrap()
        .unwrap()
    {
        FaceInbound::ForegroundChanged {
            seq,
            app_name,
            process_tag,
            ..
        } => {
            assert_eq!(
                (seq, app_name.as_str(), process_tag.as_deref()),
                (9, "Notes", Some("t"))
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        inbound.recv().await.unwrap(),
        FaceInbound::Turn {
            focus_seq: Some(9),
            ..
        }
    ));
    assert!(
        handle.is_face_present(),
        "foreground frame must not disconnect"
    );
    host.close().await;
}

#[tokio::test]
async fn v4_pending_updates_strip_for_v3_and_replay_intact_for_v4() {
    use coglet_proto::conversation::{OFFER_V3, OFFER_V4, PendingDomainUpdate, VERSION_V4};

    let dir = tempfile::tempdir().unwrap();
    let (dev, _) = device().await;
    let mut host = FacePresenceHost::bind_with_versions(
        FacePresenceConfig {
            secret_key: load_or_create_identity(&dir.path().join("identity")).unwrap(),
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            paired_device: dev.id(),
            store_path: dir.path().join("presence.db"),
            face_coglet: DEFAULT_FACE_COGLET_ID.to_owned(),
            tts: None,
        },
        &OFFER_V4,
    )
    .await
    .unwrap();
    let handle = host.handle();
    let mut inbound = host.take_inbound().unwrap();
    let mc_pending = |count: u32| {
        vec![PendingDomainUpdate {
            domain: "minecraft".into(),
            badge: PresenceBadge {
                symbol: "M".into(),
                label: "Minecraft".into(),
            },
            count,
            items: vec![],
        }]
    };

    // Remembered before any session attaches.
    assert!(
        !handle
            .send_presence_update_with_pending(1, "computer", None, mc_pending(2))
            .await
            .unwrap()
    );
    // Invalid pending_updates rejected without clobbering remembered state.
    assert!(
        handle
            .send_presence_update_with_pending(
                2,
                "computer",
                None,
                vec![PendingDomainUpdate {
                    domain: "computer".into(),
                    badge: PresenceBadge {
                        symbol: "C".into(),
                        label: "Computer".into(),
                    },
                    count: 1,
                    items: vec![],
                }],
            )
            .await
            .is_err()
    );

    // v3 session: attach replay AND live send both strip pending_updates.
    let mut v3 = connect(&dev, &host, &OFFER_V3).await;
    assert_eq!(v3.version, VERSION_V3);
    wait_present(&handle, true).await;
    let replay_v3 = tokio::time::timeout(Duration::from_secs(5), v3.next())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        replay_v3,
        Message::PresenceUpdate {
            revision: 1,
            active_app: "computer".into(),
            badge: None,
            pending_updates: vec![],
        }
    );
    assert!(
        handle
            .send_presence_update_with_pending(2, "computer", None, mc_pending(3))
            .await
            .unwrap()
    );
    let live_v3 = tokio::time::timeout(Duration::from_secs(5), v3.next())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        live_v3,
        Message::PresenceUpdate {
            revision: 2,
            active_app: "computer".into(),
            badge: None,
            pending_updates: vec![],
        }
    );
    // v3 peer attempting to send v4 ConsumeDomainUpdates is disconnected.
    conversation::write(
        &mut v3.send,
        &Message::ConsumeDomainUpdates {
            domain: "minecraft".into(),
            turn_id: "v3-illegal".into(),
        },
    )
    .await
    .unwrap();
    wait_present(&handle, false).await;
    drop(v3);

    // Subsequent v4 session receives the full unstripped pending_updates on attach replay.
    let mut v4 = connect(&dev, &host, &OFFER_V4).await;
    assert_eq!(v4.version, VERSION_V4);
    wait_present(&handle, true).await;
    let replay_v4 = tokio::time::timeout(Duration::from_secs(5), v4.next())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        replay_v4,
        Message::PresenceUpdate {
            revision: 2,
            active_app: "computer".into(),
            badge: None,
            pending_updates: mc_pending(3),
        }
    );
    conversation::write(
        &mut v4.send,
        &Message::ConsumeDomainUpdates {
            domain: "minecraft".into(),
            turn_id: "consume-turn-1".into(),
        },
    )
    .await
    .unwrap();
    let event = tokio::time::timeout(Duration::from_secs(5), inbound.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        event,
        FaceInbound::ConsumeUpdates {
            domain: "minecraft".into(),
            turn_id: "consume-turn-1".into(),
            generation: handle.generation(),
        }
    );
    host.close().await;
}

#[tokio::test]
async fn v6_carries_unread_text_and_accepts_dismissals_that_v5_may_not() {
    use coglet_proto::conversation::{OFFER_V5, OFFER_V6, PendingDomainUpdate, UnreadUpdate};

    let dir = tempfile::tempdir().unwrap();
    let (dev, _) = device().await;
    let mut host = FacePresenceHost::bind_with_versions(
        FacePresenceConfig {
            secret_key: load_or_create_identity(&dir.path().join("identity")).unwrap(),
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            paired_device: dev.id(),
            store_path: dir.path().join("presence.db"),
            face_coglet: DEFAULT_FACE_COGLET_ID.to_owned(),
            tts: None,
        },
        &OFFER_V6,
    )
    .await
    .unwrap();
    let handle = host.handle();
    let mut inbound = host.take_inbound().unwrap();
    let pending = |items: Vec<UnreadUpdate>| {
        vec![PendingDomainUpdate {
            domain: "minecraft".into(),
            badge: PresenceBadge {
                symbol: "M".into(),
                label: "Minecraft".into(),
            },
            count: 1,
            items,
        }]
    };
    let full = pending(vec![UnreadUpdate {
        id: "a1".into(),
        text: "Creeper nearby".into(),
    }]);
    handle
        .send_presence_update_with_pending(1, "computer", None, full.clone())
        .await
        .unwrap();
    async fn replayed(c: &mut Conversation) -> Vec<PendingDomainUpdate> {
        match tokio::time::timeout(Duration::from_secs(5), c.next())
            .await
            .unwrap()
        {
            Some(Message::PresenceUpdate {
                pending_updates, ..
            }) => pending_updates,
            other => panic!("{other:?}"),
        }
    }
    let dismiss = Message::DismissDomainUpdates {
        domain: "minecraft".into(),
        ids: vec!["a1".into()],
    };

    let mut v5 = connect(&dev, &host, &OFFER_V5).await;
    wait_present(&handle, true).await;
    assert_eq!(replayed(&mut v5).await, pending(vec![]));
    conversation::write(&mut v5.send, &dismiss).await.unwrap();
    wait_present(&handle, false).await;
    drop(v5);

    let mut v6 = connect(&dev, &host, &OFFER_V6).await;
    wait_present(&handle, true).await;
    assert_eq!(replayed(&mut v6).await, full);
    conversation::write(&mut v6.send, &dismiss).await.unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), inbound.recv())
            .await
            .unwrap()
            .unwrap(),
        FaceInbound::DismissUpdates {
            domain: "minecraft".into(),
            ids: vec!["a1".into()],
        }
    );
    host.close().await;
}

#[tokio::test]
async fn v5_captions_audio_and_sends_text_only_once_the_device_declines_audio() {
    use coglet_proto::conversation::{OFFER_V4, OFFER_V5};

    let dir = tempfile::tempdir().unwrap();
    let (dev, _) = device().await;
    let host = FacePresenceHost::bind_with_versions(
        FacePresenceConfig {
            secret_key: load_or_create_identity(&dir.path().join("identity")).unwrap(),
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            paired_device: dev.id(),
            store_path: dir.path().join("presence.db"),
            face_coglet: DEFAULT_FACE_COGLET_ID.to_owned(),
            tts: Some(tts(tts_server(4_000).await)),
        },
        &OFFER_V5,
    )
    .await
    .unwrap();
    let handle = host.handle();
    async fn next(c: &mut Conversation) -> Message {
        tokio::time::timeout(Duration::from_secs(5), c.next())
            .await
            .unwrap()
            .unwrap()
    }

    let mut v5 = connect(&dev, &host, &OFFER_V5).await;
    wait_present(&handle, true).await;
    assert!(handle.speak("a", "Out loud.", true).await.unwrap());
    assert_eq!(
        next(&mut v5).await,
        Message::SpeechCaption {
            turn_id: "a".into(),
            chunk: 0,
            text: "Out loud.".into(),
        }
    );
    loop {
        match next(&mut v5).await {
            Message::SpeechAudio {
                final_chunk: true, ..
            } => break,
            Message::SpeechAudio { .. } => {}
            other => panic!("{other:?}"),
        }
    }

    conversation::write(&mut v5.send, &Message::ReplyMode { audio: false })
        .await
        .unwrap();
    // No acknowledgement on the wire: speak until the change is visible.
    let mut silent = false;
    for i in 0..50 {
        let turn = format!("b{i}");
        assert!(handle.speak(&turn, "Quietly.", true).await.unwrap());
        let first = next(&mut v5).await;
        if matches!(&first, Message::SpeechReply { text, final_chunk: true, .. } if text == "Quietly.")
        {
            silent = true;
            break;
        }
        while !matches!(
            next(&mut v5).await,
            Message::SpeechAudio {
                final_chunk: true,
                ..
            }
        ) {}
    }
    assert!(silent, "a device that declines audio gets text");

    // A text turn is sent whole, so a busy device can only reject it afterwards.
    while let Ok(m) = tokio::time::timeout(Duration::from_millis(50), v5.next()).await {
        m.unwrap();
    }
    let (kept, ()) = tokio::join!(handle.speak_proactive("busy", "Later."), async {
        assert!(matches!(next(&mut v5).await, Message::SpeechReply { .. }));
        let turn_id = "busy".into();
        conversation::write(&mut v5.send, &Message::ConversationCancel { turn_id })
            .await
            .unwrap();
    });
    assert!(!kept.unwrap(), "a rejected update was not delivered");
    assert!(handle.speak_proactive("idle", "Now.").await.unwrap());
    assert!(matches!(next(&mut v5).await, Message::SpeechReply { text, .. } if text == "Now."));
    drop(v5);
    wait_present(&handle, false).await;

    // The preference belongs to a session, and older devices never see a caption.
    let mut v4 = connect(&dev, &host, &OFFER_V4).await;
    wait_present(&handle, true).await;
    assert!(handle.speak("c", "Out loud.", true).await.unwrap());
    assert!(matches!(next(&mut v4).await, Message::SpeechAudio { .. }));
    host.close().await;
}

#[tokio::test]
async fn steps_are_limited_in_rate_and_end_with_words_and_the_turn() {
    use conversation::ProgressStep::{Reading, Searching, Thinking};
    let dir = tempfile::tempdir().unwrap();
    let (dev, key) = device().await;
    let address = "127.0.0.1:0".parse().unwrap();
    let host = FacePresenceHost::bind_with_versions(
        FacePresenceConfig {
            secret_key: load_or_create_identity(&dir.path().join("identity")).unwrap(),
            bind_addr: address,
            paired_device: key.public(),
            store_path: dir.path().join("presence.db"),
            face_coglet: DEFAULT_FACE_COGLET_ID.to_owned(),
            tts: None,
        },
        &conversation::SUPPORTED_V10,
    )
    .await
    .unwrap();
    let handle = host.handle();
    let mut conv = connect(&dev, &host, &conversation::OFFER_V10).await;
    wait_present(&handle, true).await;
    let step = |step| Message::TurnProgress {
        turn_id: "t".into(),
        step,
    };
    let quiet = Duration::from_millis(600);

    // A turn that was never opened has no steps.
    handle.progress("t", Thinking);
    handle.track_progress("t");
    handle.progress("t", Thinking);
    // Only the latest of a burst follows.
    let asked = std::time::Instant::now();
    handle.progress("t", Searching);
    handle.progress("t", Reading);
    assert_eq!(conv.next().await.unwrap(), step(Thinking));
    assert_eq!(conv.next().await.unwrap(), step(Reading));
    assert!(asked.elapsed() >= Duration::from_millis(200));
    assert!(tokio::time::timeout(quiet, conv.next()).await.is_err());

    // What a step costs the thread that reports it. Words never wait for one.
    let started = std::time::Instant::now();
    for _ in 0..10_000 {
        handle.progress("t", Reading);
    }
    println!("progress(): {:?} a call", started.elapsed() / 10_000);

    // A step still waiting is dropped when words start, and none follows the last word.
    handle.progress("t", Thinking);
    assert_eq!(conv.next().await.unwrap(), step(Thinking));
    handle.progress("t", Searching);
    assert!(handle.speak("t", "Found it.", true).await.unwrap());
    handle.progress("t", Reading);
    assert!(matches!(
        conv.next().await.unwrap(),
        Message::SpeechReply { .. }
    ));
    assert!(tokio::time::timeout(quiet, conv.next()).await.is_err());

    // Completion clears even a turn that has only shown a step.
    handle.track_progress("done");
    handle.progress("done", Thinking);
    handle.progress("done", Searching);
    assert!(handle.finish_turn("done").await.unwrap());
    handle.progress("done", Reading);
    assert!(matches!(
        conv.next().await.unwrap(),
        Message::TurnProgress { .. }
    ));
    assert!(matches!(
        conv.next().await.unwrap(),
        Message::TurnDone { .. }
    ));
    assert!(tokio::time::timeout(quiet, conv.next()).await.is_err());

    // A failed turn takes its waiting step with it.
    handle.track_progress("u");
    handle.progress("u", Thinking);
    handle.progress("u", Searching);
    assert!(handle.fail_turn("u").await.unwrap());
    handle.progress("u", Reading);
    assert!(matches!(
        conv.next().await.unwrap(),
        Message::TurnProgress { step: Thinking, .. }
    ));
    assert!(matches!(
        conv.next().await.unwrap(),
        Message::ConversationError { .. }
    ));
    assert!(tokio::time::timeout(quiet, conv.next()).await.is_err());
    drop(conv);
    wait_present(&handle, false).await;
    host.close().await;
}
