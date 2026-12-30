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

#[tokio::test]
async fn helper_v4_consume_domain_updates_and_v3_local_error_without_stream_break() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let router = endpoint().await;
        let mut child = Command::new(env!("CARGO_BIN_EXE_softmax-hub-link"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        input
            .write_all(format!("{}\n", json!({"key":"64".repeat(32)})).as_bytes())
            .await
            .unwrap();
        let ready = event(&mut lines).await;
        let device = ready["device"].as_str().unwrap().parse().unwrap();
        let server = router.clone();
        let serving = tokio::spawn(async move {
            let c4 = loop { if let Ok(c) = server.accept().await.unwrap().await { break c; } };
            let (mut send4, mut recv4, v4) =
                conversation::accept_versioned_with(&c4, device, &conversation::OFFER_V4)
                    .await
                    .unwrap();
            assert_eq!(v4, 4);
            conversation::write(
                &mut send4,
                &Message::PresenceUpdate {
                    revision: 1,
                    active_app: "computer".into(),
                    badge: None,
                    pending_updates: vec![conversation::PendingDomainUpdate {
                        domain: "minecraft".into(),
                        badge: conversation::PresenceBadge {
                            symbol: "M".into(),
                            label: "Minecraft".into(),
                        },
                        count: 2,
                        items: vec![],
                    }],
                },
            )
            .await
            .unwrap();
            assert_eq!(
                conversation::read(&mut recv4).await.unwrap(),
                Message::ConversationTurn {
                    text: "first".into(),
                    turn_id: "turn-old".into(),
                    source: Source::Text,
                    focus_seq: None,
                }
            );
            assert_eq!(
                conversation::read(&mut recv4).await.unwrap(),
                Message::ConversationCancel {
                    turn_id: "turn-old".into(),
                }
            );
            assert_eq!(
                conversation::read(&mut recv4).await.unwrap(),
                Message::ConsumeDomainUpdates {
                    domain: "minecraft".into(),
                    turn_id: "turn-consume".into(),
                }
            );
            conversation::write(
                &mut send4,
                &Message::SpeechReply {
                    turn_id: "turn-consume".into(),
                    text: "Update from Minecraft: Creeper nearby.".into(),
                    chunk: 0,
                    final_chunk: true,
                },
            )
            .await
            .unwrap();
            let _ = conversation::read(&mut recv4).await;
            c4.close(0u32.into(), b"done v4");

            let c3 = loop { if let Ok(c) = server.accept().await.unwrap().await { break c; } };
            let (mut send3, mut recv3, v3) =
                conversation::accept_versioned_with(&c3, device, &conversation::OFFER_V3)
                    .await
                    .unwrap();
            assert_eq!(v3, 3);
            assert_eq!(
                conversation::read(&mut recv3).await.unwrap(),
                Message::ConversationTurn {
                    text: "after-refusal".into(),
                    turn_id: "turn-v3-ok".into(),
                    source: Source::Text,
                    focus_seq: None,
                }
            );
            conversation::write(
                &mut send3,
                &Message::TurnDone {
                    turn_id: "turn-v3-ok".into(),
                },
            )
            .await
            .unwrap();
            let _ = conversation::read(&mut recv3).await;
            c3.close(0u32.into(), b"done v3");
        });

        let pairing = json!({
            "hub": router.id().to_string(),
            "addresses": router.addr().ip_addrs().map(|a| a.to_string()).collect::<Vec<_>>()
        });

        input.write_all(format!("{pairing}\n").as_bytes()).await.unwrap();
        let connected = event(&mut lines).await;
        assert_eq!(connected["state"], "connected");
        assert_eq!(connected["conversation_version"], 4);
        let presence = event(&mut lines).await;
        assert_eq!(presence["type"], "presence_update");
        assert_eq!(presence["pending_updates"][0]["domain"], "minecraft");
        assert_eq!(presence["pending_updates"][0]["count"], 2);

        let cmd_old = json!({"type":"conversation_turn","turn_id":"turn-old","text":"first","source":"text"});
        input.write_all(format!("{cmd_old}\n").as_bytes()).await.unwrap();
        let cmd_consume = json!({"type":"consume_domain_updates","domain":"minecraft","turn_id":"turn-consume"});
        input.write_all(format!("{cmd_consume}\n").as_bytes()).await.unwrap();
        let reply = event(&mut lines).await;
        assert_eq!(reply["type"], "speech_reply");
        assert_eq!(reply["turn_id"], "turn-consume");
        input.write_all(b"{}\n").await.unwrap();
        assert_eq!(event(&mut lines).await["state"], "offline");

        input.write_all(format!("{pairing}\n").as_bytes()).await.unwrap();
        let connected_v3 = event(&mut lines).await;
        assert_eq!(connected_v3["state"], "connected");
        assert_eq!(connected_v3["conversation_version"], 3);
        let cmd_refused = json!({"type":"consume_domain_updates","domain":"minecraft","turn_id":"turn-v3-refused"});
        input.write_all(format!("{cmd_refused}\n").as_bytes()).await.unwrap();
        let err = event(&mut lines).await;
        assert_eq!(err["type"], "conversation_error");
        assert_eq!(err["turn_id"], "turn-v3-refused");
        let cmd_ok = json!({"type":"conversation_turn","turn_id":"turn-v3-ok","text":"after-refusal","source":"text"});
        input.write_all(format!("{cmd_ok}\n").as_bytes()).await.unwrap();
        let done = event(&mut lines).await;
        assert_eq!(done["type"], "turn_done");
        assert_eq!(done["turn_id"], "turn-v3-ok");
        input.write_all(b"{}\n").await.unwrap();
        assert_eq!(event(&mut lines).await["state"], "offline");

        serving.await.unwrap();
        drop(input);
        assert!(child.wait().await.unwrap().success());
        router.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn helper_replays_reply_mode_relays_captions_and_rejects_updates_during_a_turn() {
    tokio::time::timeout(Duration::from_secs(30), async {
        let router = endpoint().await;
        let mut child = Command::new(env!("CARGO_BIN_EXE_softmax-hub-link"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        input
            .write_all(format!("{}\n", json!({"key":"66".repeat(32)})).as_bytes())
            .await
            .unwrap();
        let ready = event(&mut lines).await;
        let device = ready["device"].as_str().unwrap().parse().unwrap();
        let server = router.clone();
        let serving = tokio::spawn(async move {
            let c = loop {
                if let Ok(c) = server.accept().await.unwrap().await {
                    break c;
                }
            };
            let (mut send, mut recv, version) =
                conversation::accept_versioned_with(&c, device, &conversation::OFFER_V5)
                    .await
                    .unwrap();
            assert_eq!(version, 5);
            assert_eq!(
                conversation::read(&mut recv).await.unwrap(),
                Message::ReplyMode { audio: false }
            );
            assert_eq!(
                conversation::read(&mut recv).await.unwrap(),
                Message::ReplyMode { audio: true }
            );
            conversation::write(
                &mut send,
                &Message::SpeechCaption {
                    turn_id: "p".into(),
                    chunk: 0,
                    text: "Hello".into(),
                },
            )
            .await
            .unwrap();
            for (turn_id, text) in [("update", "Lost?"), ("p", "Bye")] {
                conversation::write(
                    &mut send,
                    &Message::SpeechReply {
                        turn_id: turn_id.into(),
                        text: text.into(),
                        chunk: 0,
                        final_chunk: true,
                    },
                )
                .await
                .unwrap();
            }
            assert_eq!(
                conversation::read(&mut recv).await.unwrap(),
                Message::ConversationCancel {
                    turn_id: "update".into()
                }
            );
            assert!(conversation::read(&mut recv).await.is_err());

            // v6 also takes dismissals; the v5 session above must not have seen one.
            let c = loop {
                if let Ok(c) = server.accept().await.unwrap().await {
                    break c;
                }
            };
            let (mut send, mut recv, version) =
                conversation::accept_versioned_with(&c, device, &conversation::OFFER_V6)
                    .await
                    .unwrap();
            assert_eq!(version, 6);
            assert_eq!(
                conversation::read(&mut recv).await.unwrap(),
                Message::ReplyMode { audio: true }
            );
            conversation::write(
                &mut send,
                &Message::PresenceUpdate {
                    revision: 1,
                    active_app: "minecraft".into(),
                    badge: None,
                    pending_updates: vec![conversation::PendingDomainUpdate {
                        domain: "minecraft".into(),
                        badge: conversation::PresenceBadge {
                            symbol: "M".into(),
                            label: "Minecraft".into(),
                        },
                        count: 1,
                        items: vec![conversation::UnreadUpdate {
                            id: "a1".into(),
                            text: "Creeper nearby".into(),
                        }],
                    }],
                },
            )
            .await
            .unwrap();
            assert_eq!(
                conversation::read(&mut recv).await.unwrap(),
                Message::DismissDomainUpdates {
                    domain: "minecraft".into(),
                    ids: vec!["a1".into()],
                }
            );
        });
        input
            .write_all(b"{\"type\":\"reply_mode\",\"audio\":false}\n")
            .await
            .unwrap();
        let pairing = json!({
            "hub": router.id().to_string(),
            "addresses": router.addr().ip_addrs().map(|a| a.to_string()).collect::<Vec<_>>()
        });
        input
            .write_all(format!("{pairing}\n").as_bytes())
            .await
            .unwrap();
        assert_eq!(event(&mut lines).await["conversation_version"], 5);
        input
            .write_all(b"{\"type\":\"reply_mode\",\"audio\":true}\n")
            .await
            .unwrap();
        let caption = event(&mut lines).await;
        assert_eq!(caption["type"], "speech_caption");
        assert_eq!(caption["text"], "Hello");
        assert_eq!(event(&mut lines).await["text"], "Bye");

        let dismiss = json!({"type":"dismiss_domain_updates","domain":"minecraft","ids":["a1"]});
        input
            .write_all(format!("{dismiss}\n{{}}\n").as_bytes())
            .await
            .unwrap();
        assert_eq!(event(&mut lines).await["state"], "offline");
        input
            .write_all(format!("{pairing}\n").as_bytes())
            .await
            .unwrap();
        assert_eq!(event(&mut lines).await["conversation_version"], 6);
        let presence = event(&mut lines).await;
        assert_eq!(
            presence["pending_updates"][0]["items"],
            json!([{"id":"a1","text":"Creeper nearby"}])
        );
        input
            .write_all(format!("{dismiss}\n").as_bytes())
            .await
            .unwrap();
        serving.await.unwrap();
        drop(input);
        assert!(child.wait().await.unwrap().success());
        router.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn helper_conversation_timeout_emits_offline_and_closes_link() {
    use coglet_hub::Kernel;
    use coglet_proto::transport::{ALPN as LINK_ALPN, Role, Session};
    use std::sync::Arc;

    tokio::time::timeout(Duration::from_secs(60), async {
        let router = Endpoint::builder(presets::Minimal)
            .alpns(vec![LINK_ALPN.to_vec(), conversation::ALPN.to_vec()])
            .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
            .unwrap()
            .bind()
            .await
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let kernel =
            Arc::new(Kernel::open(dir.path(), router.id(), Arc::new(|| Some(1_000))).unwrap());
        let mut child = Command::new(env!("CARGO_BIN_EXE_softmax-hub-link"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        input
            .write_all(format!("{}\n", json!({"key":"65".repeat(32)})).as_bytes())
            .await
            .unwrap();
        let ready = event(&mut lines).await;
        assert_eq!(ready["state"], "ready");
        let device = ready["device"].as_str().unwrap().parse().unwrap();
        kernel.open_window(Duration::from_secs(60)).await.unwrap();
        let invite = kernel
            .invite(device, Duration::from_secs(60), vec![])
            .await
            .unwrap();

        let (link_closed_tx, mut link_closed_rx) = tokio::sync::mpsc::unbounded_channel();
        let (stalled_tx, stalled_rx) = tokio::sync::oneshot::channel();
        let server = router.clone();
        let serving = tokio::spawn(async move {
            let mut stalled_tx = Some(stalled_tx);
            let mut _held_conv = None;
            while let Some(incoming) = server.accept().await {
                let Ok(c) = incoming.await else {
                    continue;
                };
                if c.alpn() == LINK_ALPN {
                    let k = kernel.clone();
                    let id = server.id();
                    let tx = link_closed_tx.clone();
                    tokio::spawn(async move {
                        let c_watch = c.clone();
                        let _ = Session::new(c, id, Role::Hub).unwrap().serve(k).await;
                        let err = c_watch.closed().await;
                        let _ = tx.send(format!("{err:?}"));
                    });
                } else if c.alpn() == conversation::ALPN {
                    // Accept QUIC transport, then stall before opening/writing Conversation Hello
                    // so Conversation::connect_offering hits its 3s tokio timeout.
                    _held_conv = Some(c);
                    if let Some(tx) = stalled_tx.take() {
                        let _ = tx.send(());
                    }
                    let _ = tokio::time::sleep(Duration::from_secs(10)).await;
                    break;
                }
            }
        });

        let pairing = json!({
            "hub": router.id().to_string(),
            "addresses": router.addr().ip_addrs().map(|a| a.to_string()).collect::<Vec<_>>(),
            "invite": invite,
        });
        input
            .write_all(format!("{pairing}\n").as_bytes())
            .await
            .unwrap();
        let first = event(&mut lines).await;
        assert_eq!(first["state"], "offline", "unexpected event: {first}");
        stalled_rx.await.unwrap();
        let saw_timeout_close = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(reason) = link_closed_rx.recv().await {
                if reason.contains("conversation timeout") {
                    return true;
                }
            }
            false
        })
        .await
        .unwrap();
        assert!(saw_timeout_close);

        drop(input);
        serving.abort();
        assert!(child.wait().await.unwrap().success());
        router.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn image_helper_negotiates_and_legacy_router_refuses_without_dropping_picture() {
    tokio::time::timeout(Duration::from_secs(45), async {
        let router = endpoint().await;
        let mut child = Command::new(env!("CARGO_BIN_EXE_softmax-hub-link"))
            .stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        input.write_all(format!("{}\n", json!({"key":"65".repeat(32)})).as_bytes()).await.unwrap();
        let device = event(&mut lines).await["device"].as_str().unwrap().parse().unwrap();
        let server = router.clone();
        let serving = tokio::spawn(async move {
            for version in [10, 7, 6] {
                let c = loop { if let Ok(c) = server.accept().await.unwrap().await { break c; } };
                let (mut send, mut recv, _) = conversation::accept_versioned_with(&c, device, &[version]).await.unwrap();
                if version >= 7 {
                    let turn = conversation::read(&mut recv).await.unwrap();
                    assert!(matches!(&turn, Message::ConversationImageTurn { image, .. } if image.valid() && image.data.len() > 16384));
                    conversation::write(&mut send, &Message::TurnDone { turn_id: "picture".into() }).await.unwrap();
                } else {
                    assert!(tokio::time::timeout(Duration::from_millis(300), conversation::read(&mut recv)).await.is_err());
                    let text = conversation::read(&mut recv).await.unwrap();
                    assert!(matches!(text, Message::ConversationTurn { .. }));
                    conversation::write(&mut send, &Message::TurnDone { turn_id: "text".into() }).await.unwrap();
                }
                // Keep the connection until the client asks for disconnect.
                c.closed().await;
            }
        });
        let pairing = json!({"hub":router.id().to_string(),"addresses":router.addr().ip_addrs().map(|a| a.to_string()).collect::<Vec<_>>()});
        // Canonical PNG header plus zero bytes, at the exact encoded cap.
        let mut bytes = vec![0u8; 122880]; bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        let data = conversation::encode_base64(&bytes);
        for version in [10, 7, 6] {
            input.write_all(format!("{pairing}\n").as_bytes()).await.unwrap();
            assert_eq!(event(&mut lines).await["conversation_version"], version);
            let turn = json!({"type":"conversation_image_turn","turn_id":"picture","text":"What is here?","image":{"type":"image/png","data":data}});
            input.write_all(format!("{turn}\n").as_bytes()).await.unwrap();
            assert_eq!(event(&mut lines).await["type"], if version >= 7 { "turn_done" } else { "conversation_error" });
            if version == 6 {
                tokio::time::sleep(Duration::from_millis(400)).await;
                input.write_all(format!("{}\n", json!({"type":"conversation_turn","text":"still works","turn_id":"text","source":"text"})).as_bytes()).await.unwrap();
                assert_eq!(event(&mut lines).await["type"], "turn_done");
            }
            input.write_all(b"{}\n").await.unwrap();
            assert_eq!(event(&mut lines).await["state"], "offline");
        }
        serving.await.unwrap(); drop(input);
        assert!(child.wait().await.unwrap().success()); router.close().await;
    }).await.unwrap();
}
