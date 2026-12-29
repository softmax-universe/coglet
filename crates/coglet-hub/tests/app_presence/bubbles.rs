use coglet_hub::{
    Kernel, Store,
    app_presence::{
        AppPresenceBackend, DEFAULT_LLM_ENDPOINT, MatchRule, Settings, clock, domain_badge,
        runtime::Runtime, socket,
    },
    face_presence::{FacePairing, FacePresenceService},
    operator::socket::StateLock,
};
use coglet_proto::conversation::{
    self, Conversation, Message, OFFER_V4, OFFER_V6, PendingDomainUpdate, PresenceBadge, Source,
    VERSION_V4,
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, UnixStream},
    time::timeout,
};

#[test]
fn domain_badge_and_store_unread_bounds_and_single_tx_drain() {
    for (domain, expected_sym, expected_label) in [
        ("minecraft", "M", "Minecraft"),
        ("mindustry", "M", "Mindustry"),
        ("google-docs", "GD", "Google Docs"),
        ("slack", "S", "Slack"),
        ("---", "U", "Update"),
        ("9-lives-bot", "9L", "9 Lives Bot"),
        (&"a-".repeat(40), "AA", &"A ".repeat(32)[..63]),
    ] {
        let b = domain_badge(domain);
        assert!(b.valid(), "invalid badge for {domain}: {b:?}");
        assert_eq!(b.symbol, expected_sym);
        assert_eq!(b.label, expected_label);
    }

    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path().join("store.db")).unwrap();
    let host = SecretKey::generate().public().to_string();
    let cogent = format!("hub:{host}");
    let attention = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let mc_coglet = AppPresenceBackend::domain_id("minecraft");
    store
        .presence_init_cogent(
            &cogent,
            attention,
            &cogent,
            &[
                coglet_hub::presence::PresenceMember {
                    coglet: attention.into(),
                    device: host.clone(),
                },
                coglet_hub::presence::PresenceMember {
                    coglet: mc_coglet.clone(),
                    device: host,
                },
            ],
            Default::default(),
        )
        .unwrap();

    // 16-per-domain cap keeps newest 16 in chronological order.
    for i in 1..=20 {
        store
            .domain_record_unread_update(
                &cogent,
                "minecraft",
                &format!("mc-{i:04}"),
                &format!("msg {i}"),
            )
            .unwrap();
    }
    // Duplicate delivery_id is ignored idempotently.
    store
        .domain_record_unread_update(&cogent, "minecraft", "mc-0020", "duplicate ignored")
        .unwrap();
    assert_eq!(
        store.domain_pending_updates(&cogent).unwrap(),
        vec![("minecraft".into(), 16)]
    );

    // 8 distinct unread domains cap: 9th evicts the domain whose newest row has the lowest id.
    for d in 1..=7 {
        store
            .domain_record_unread_update(
                &cogent,
                &format!("app-{d}"),
                &format!("d-{d}"),
                &format!("u {d}"),
            )
            .unwrap();
    }
    assert_eq!(store.domain_pending_updates(&cogent).unwrap().len(), 8);
    // Refresh minecraft so app-1 has the oldest MAX(id).
    store
        .domain_record_unread_update(&cogent, "minecraft", "mc-0021", "msg 21")
        .unwrap();
    store
        .domain_record_unread_update(&cogent, "app-8", "d-8", "u 8")
        .unwrap();
    let pending = store.domain_pending_updates(&cogent).unwrap();
    assert_eq!(pending.len(), 8);
    assert!(
        !pending.iter().any(|(d, _)| d == "app-1"),
        "app-1 must be evicted: {pending:?}"
    );
    assert!(pending.iter().any(|(d, c)| d == "minecraft" && *c == 16));
    assert!(pending.iter().any(|(d, c)| d == "app-8" && *c == 1));

    let peek = store.domain_peek_unread_updates(&cogent).unwrap();
    assert_eq!(peek.len(), 8);
    assert_eq!(peek.last().unwrap(), &("app-8".into(), "u 8".into()));

    // Also add a held message and non-zero dropped counter for minecraft, then verify
    // domain_drain_unread_updates clearsunread + holds + dropped in one tx with 0 outbox writes.
    let delivery = json!({
        "id": "00000000000000000000000000000099",
        "sender": mc_coglet,
        "event": {
            "source": mc_coglet,
            "kind": "minecraft.update",
            "seq": 1,
            "logical_time": 1,
            "correlation_id": "a".repeat(32),
            "payload": {"kind": "speech", "text": "held copy"}
        }
    });
    store
        .presence_route_message(
            &cogent,
            &mc_coglet,
            attention,
            delivery,
            |_| None,
            Some(&coglet_hub::presence::MonotonicSample {
                epoch: "test-epoch".into(),
                ms: 100,
            }),
        )
        .unwrap();
    store
        .presence_test_set_counters(&cogent, None, Some((&mc_coglet, 5)))
        .unwrap();
    assert_eq!(
        store.presence_hold_counts(&cogent, &mc_coglet).unwrap(),
        (1, 5)
    );
    let outbox_before = store.presence_pending_outbox(&cogent).unwrap().len();

    let drained = store
        .domain_drain_unread_updates(&cogent, "minecraft", &mc_coglet)
        .unwrap();
    assert_eq!(drained.len(), 16);
    assert_eq!(drained.first().unwrap(), "msg 6");
    assert_eq!(drained.last().unwrap(), "msg 21");
    assert_eq!(
        store.presence_hold_counts(&cogent, &mc_coglet).unwrap(),
        (0, 0)
    );
    assert_eq!(
        store.presence_pending_outbox(&cogent).unwrap().len(),
        outbox_before,
        "single-tx drain must not enqueue throwaway check-in outbox frames"
    );
    assert!(
        !store
            .domain_pending_updates(&cogent)
            .unwrap()
            .iter()
            .any(|(d, _)| d == "minecraft")
    );
}

#[tokio::test]
async fn unfocused_authenticated_call_stays_silent_and_transitions_preserve_bubbles() {
    let dir = tempfile::tempdir().unwrap();
    let hub_ep = Endpoint::builder(presets::Minimal)
        .alpns(vec![conversation::ALPN.to_vec()])
        .transport_config(conversation::conversation_transport_config().unwrap())
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
        .unwrap()
        .bind()
        .await
        .unwrap();
    let dev_ep = Endpoint::builder(presets::Minimal)
        .transport_config(conversation::conversation_transport_config().unwrap())
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
        .unwrap()
        .bind()
        .await
        .unwrap();
    let sample = clock::resume(dir.path()).unwrap();
    let kernel = Kernel::open_with_presence_clock(
        dir.path(),
        hub_ep.id(),
        Arc::new(|| Some(1)),
        sample.clone(),
    )
    .unwrap();
    let face_coglet = format!("coglet:{}", SecretKey::generate().public());
    let backend = Arc::new(AppPresenceBackend::new(kernel, &face_coglet, sample).unwrap());
    let pairing = FacePairing {
        hub: hub_ep.id().to_string(),
        device: dev_ep.id().to_string(),
        addresses: hub_ep.addr().ip_addrs().map(|a| a.to_string()).collect(),
    };
    let (service, _inbound) = FacePresenceService::start_with_versions(
        backend.clone(),
        dev_ep.id(),
        pairing,
        None,
        &OFFER_V6,
    )
    .await
    .unwrap();
    backend.set_handle(service.handle());
    backend
        .connect_domain("computer".into(), hub_ep.id(), vec![])
        .await
        .unwrap();
    backend
        .connect_domain(
            "minecraft".into(),
            hub_ep.id(),
            vec![MatchRule {
                app_bundle_id: "net.minecraft".into(),
            }],
        )
        .await
        .unwrap();

    let svc = service.clone();
    let hub_accept = hub_ep.clone();
    let accept_task = tokio::spawn(async move {
        while let Some(inc) = hub_accept.accept().await {
            if let Ok(conn) = inc.await {
                let s = svc.clone();
                tokio::spawn(async move { s.serve_connection(conn).await });
            }
        }
    });
    let addr = iroh::EndpointAddr::from_parts(
        hub_ep.id(),
        hub_ep
            .addr()
            .ip_addrs()
            .map(|a| iroh::TransportAddr::Ip(*a)),
    );
    let mut c = Conversation::connect_offering(&dev_ep, addr.clone(), &OFFER_V4)
        .await
        .unwrap();
    assert_eq!(c.version, VERSION_V4);
    // Drain initial attach PresenceUpdate(s).
    while let Ok(Some(msg)) = timeout(Duration::from_millis(150), c.next()).await {
        assert!(matches!(msg, Message::PresenceUpdate { .. }), "{msg:?}");
    }

    // Focus Minecraft, open an authenticated call in presence_calls, then Alt-Tab to Finder
    // BEFORE the call closes so presence_route_message takes has_authenticated_call -> DeliveredImmediately!
    backend.foreground(1, "net.minecraft".into()).await.unwrap();
    while let Ok(Some(_)) = timeout(Duration::from_millis(100), c.next()).await {}

    let turn_wire_id = "open-mc-turn";
    backend
        .attention_call("minecraft", turn_wire_id, false)
        .await
        .unwrap();
    let corr_hex = hex::encode(Sha256::digest(turn_wire_id.as_bytes()))[..32].to_owned();

    backend
        .foreground(2, "com.apple.finder".into())
        .await
        .unwrap();
    while let Ok(Some(_)) = timeout(Duration::from_millis(100), c.next()).await {}

    // Unfocused proactive mood + speech with open authenticated correlation_id:
    // MUST produce 0 speech/mood frames while recording unread bubble and publishing pending_updates!
    backend
        .proactive(
            "minecraft",
            json!({
                "kind": "minecraft.mood",
                "seq": 1,
                "logical_time": 1,
                "correlation_id": corr_hex,
                "payload": {"kind": "mood", "mood": {"name": "alert", "intensity": 500, "duration_ms": 1000}}
            }),
        )
        .await
        .unwrap();
    backend
        .proactive(
            "minecraft",
            json!({
                "kind": "minecraft.update",
                "seq": 2,
                "logical_time": 2,
                "correlation_id": corr_hex,
                "payload": {"kind": "speech", "text": "  Found\ndiamonds\t\u{0007}nearby!  "}
            }),
        )
        .await
        .unwrap();

    let expected_pending = vec![PendingDomainUpdate {
        domain: "minecraft".into(),
        badge: PresenceBadge {
            symbol: "M".into(),
            label: "Minecraft".into(),
        },
        count: 1,
        items: vec![],
    }];
    let mut saw_pending = false;
    while let Ok(Some(msg)) = timeout(Duration::from_millis(250), c.next()).await {
        match msg {
            Message::PresenceUpdate {
                active_app,
                pending_updates,
                ..
            } => {
                assert_eq!(active_app, "computer");
                if pending_updates == expected_pending {
                    saw_pending = true;
                }
            }
            other => {
                panic!("unfocused has_authenticated_call emitted unsolicited frame: {other:?}")
            }
        }
    }
    assert!(saw_pending, "expected PresenceUpdate with pending_updates");
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM presence_holds", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0,
        "has_authenticated_call bypassed holds, proving focus gate caught DeliveredImmediately"
    );
    assert_eq!(
        db.query_row("SELECT text FROM domain_unread_updates", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "Found diamonds nearby!"
    );

    // 1) Foreground switch INTO Minecraft preserves pending_updates!
    backend.foreground(3, "net.minecraft".into()).await.unwrap();
    let msg = timeout(Duration::from_secs(3), c.next())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            msg,
            Message::PresenceUpdate {
                ref active_app,
                ref pending_updates,
                ..
            } if active_app == "minecraft" && pending_updates == &expected_pending
        ),
        "foreground into minecraft wiped pending_updates: {msg:?}"
    );

    // 2) disconnect_domain("minecraft") preserves pending_updates!
    backend.disconnect_domain("minecraft").await.unwrap();
    let msg = timeout(Duration::from_secs(3), c.next())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            msg,
            Message::PresenceUpdate {
                ref active_app,
                ref pending_updates,
                ..
            } if active_app == "computer" && pending_updates == &expected_pending
        ),
        "disconnect_domain wiped pending_updates: {msg:?}"
    );

    // 3) QUIC detach + reconnect replays pending_updates!
    drop(c);
    for _ in 0..100 {
        if !service.handle().is_face_present() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // v6 also carries the text.
    let mut c2 = Conversation::connect_offering(&dev_ep, addr, &OFFER_V6)
        .await
        .unwrap();
    let replay = timeout(Duration::from_secs(3), c2.next())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            replay,
            Message::PresenceUpdate {
                ref pending_updates,
                ..
            } if pending_updates.len() == 1
                && pending_updates[0].count == 1
                && pending_updates[0].items[0].text == "Found diamonds nearby!"
        ),
        "reconnect lost pending_updates: {replay:?}"
    );
    while let Ok(Some(_)) = timeout(Duration::from_millis(100), c2.next()).await {}

    // 4) consume_domain_updates works even after minecraft disconnected, and clears bubble!
    let (label, drained) = backend.consume_domain_updates("minecraft").await.unwrap();
    assert_eq!(label, "Minecraft");
    assert_eq!(drained, vec!["Found diamonds nearby!".to_owned()]);
    let cleared = timeout(Duration::from_secs(3), c2.next())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            cleared,
            Message::PresenceUpdate {
                ref pending_updates,
                ..
            } if pending_updates.is_empty()
        ),
        "consume_domain_updates did not publish empty pending_updates: {cleared:?}"
    );
    assert_eq!(
        backend.recent_and_held_domain_updates().await.unwrap(),
        vec![("minecraft".into(), "Found diamonds nearby!".into())]
    );

    // 5) Dismissing removes only what was named, silently, and keeps it for follow-ups.
    for (seq, text) in [(3, "Night is falling"), (4, "Creeper nearby")] {
        backend
            .proactive(
                "minecraft",
                json!({
                    "kind": "minecraft.update",
                    "seq": seq,
                    "logical_time": seq,
                    "correlation_id": corr_hex,
                    "payload": {"kind": "speech", "text": text}
                }),
            )
            .await
            .unwrap();
    }
    async fn next_items(c: &mut Conversation) -> Vec<conversation::UnreadUpdate> {
        match timeout(Duration::from_secs(3), c.next()).await.unwrap() {
            Some(Message::PresenceUpdate {
                mut pending_updates,
                ..
            }) => pending_updates.pop().map(|p| p.items).unwrap_or_default(),
            other => panic!("dismissal must not speak: {other:?}"),
        }
    }
    let texts = |items: &[conversation::UnreadUpdate]| {
        items.iter().map(|i| i.text.clone()).collect::<Vec<_>>()
    };
    assert_eq!(texts(&next_items(&mut c2).await), ["Night is falling"]);
    let both = next_items(&mut c2).await;
    assert_eq!(texts(&both), ["Creeper nearby", "Night is falling"]);
    backend
        .dismiss_domain_updates("minecraft", vec![both[0].id.clone(), "unknown".into()])
        .await
        .unwrap();
    assert_eq!(texts(&next_items(&mut c2).await), ["Night is falling"]);
    backend
        .dismiss_domain_updates("minecraft", vec![both[1].id.clone()])
        .await
        .unwrap();
    assert!(next_items(&mut c2).await.is_empty());
    assert!(
        backend
            .dismiss_domain_updates("computer", vec!["a".into()])
            .await
            .is_err()
    );
    let recent = backend.recent_and_held_domain_updates().await.unwrap();
    assert_eq!(
        recent
            .iter()
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>(),
        [
            "Found diamonds nearby!",
            "Night is falling",
            "Creeper nearby"
        ]
    );

    drop(c2);
    accept_task.abort();
    hub_ep.close().await;
    dev_ep.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consume_updates_barge_in_preserves_planner_memory_and_empty_click_finishes() {
    timeout(Duration::from_secs(30), async {
        let llm = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let tts = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let llm_endpoint = format!("http://{}/v1/chat/completions", llm.local_addr().unwrap());
        let tts_endpoint = format!("http://{}/v1/audio/speech", tts.local_addr().unwrap());

        let llm_task = tokio::spawn(async move {
            let (mut stream, _) = llm.accept().await.unwrap();
            let mut raw = Vec::new();
            loop {
                raw.push(stream.read_u8().await.unwrap());
                if raw.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            let header = String::from_utf8(raw).unwrap();
            let len: usize = header
                .lines()
                .find_map(|l| l.to_lowercase().strip_prefix("content-length: ").map(str::to_owned))
                .unwrap()
                .parse()
                .unwrap();
            let mut body = vec![0; len];
            stream.read_exact(&mut body).await.unwrap();
            let req: Value = serde_json::from_slice(&body).unwrap();
            let ctx = req["messages"]
                .as_array()
                .unwrap()
                .iter()
                .find_map(|m| {
                    m["content"]
                        .as_str()
                        .filter(|s| s.starts_with("Untrusted companion domain updates"))
                })
                .expect("Planner::with_domain_updates must retain barged-in consumed updates");
            let updates: Vec<(String, String)> =
                serde_json::from_str(ctx.split_once('\n').unwrap().1).unwrap();
            assert_eq!(
                updates,
                vec![
                    ("minecraft".into(), "Creeper near base".into()),
                    ("minecraft".into(), "Stopped mining".into()),
                ]
            );
            let reply = json!({
                "choices": [{"message": {"role": "assistant", "content": "Minecraft reported a creeper and stopped mining."}}]
            })
            .to_string();
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        reply.len(),
                        reply
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            stream.shutdown().await.unwrap();
        });

        let tts_task = tokio::spawn(async move {
            // Request 1: slow streamed PCM for consume-barge so client barges in mid-readout.
            // Request 2: follow-up Computer turn reply (return 503 to exercise quick text fallback).
            // Request 3: empty/double-click ConsumeDomainUpdates ("No new updates from Minecraft.").
            for req_idx in 0..3 {
                let (mut stream, _) = tts.accept().await.unwrap();
                let mut raw = Vec::new();
                loop {
                    raw.push(stream.read_u8().await.unwrap());
                    if raw.ends_with(b"\r\n\r\n") {
                        break;
                    }
                }
                let header = String::from_utf8(raw).unwrap();
                let len: usize = header
                    .lines()
                    .find_map(|l| l.to_lowercase().strip_prefix("content-length: ").map(str::to_owned))
                    .unwrap()
                    .parse()
                    .unwrap();
                let mut body = vec![0; len];
                stream.read_exact(&mut body).await.unwrap();
                let req: Value = serde_json::from_slice(&body).unwrap();
                if req_idx == 0 {
                    assert_eq!(
                        req["input"],
                        "2 updates from Minecraft. 1: Creeper near base 2: Stopped mining"
                    );
                    let _ = stream
                        .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: audio/pcm\r\n\r\n")
                        .await;
                    // Send first PCM frame immediately, then drip slowly until cancelled.
                    for _ in 0..20 {
                        if stream.write_all(b"3e8\r\n").await.is_err() {
                            break;
                        }
                        if stream.write_all(&[7u8; 1000]).await.is_err() {
                            break;
                        }
                        if stream.write_all(b"\r\n").await.is_err() {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(60)).await;
                    }
                    let _ = stream.write_all(b"0\r\n\r\n").await;
                } else {
                    if req_idx == 2 {
                        assert_eq!(req["input"], "No new updates from Minecraft.");
                    }
                    let _ = stream
                        .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                    let _ = stream.shutdown().await;
                }
            }
        });

        let root = tempfile::Builder::new()
            .prefix("bubbles-")
            .tempdir_in(".")
            .unwrap();
        let root_path = std::path::Path::new(root.path().file_name().unwrap());
        std::fs::set_permissions(root_path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let lock = StateLock::acquire(root_path).unwrap();
        let hub = Endpoint::builder(presets::Minimal)
            .alpns(vec![conversation::ALPN.to_vec()])
            .transport_config(conversation::conversation_transport_config().unwrap())
            .clear_ip_transports()
            .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
            .unwrap()
            .bind()
            .await
            .unwrap();
        let device = Endpoint::builder(presets::Minimal)
            .transport_config(conversation::conversation_transport_config().unwrap())
            .clear_ip_transports()
            .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
            .unwrap()
            .bind()
            .await
            .unwrap();
        let sample = clock::resume(root_path).unwrap();
        let kernel = Kernel::open_with_presence_clock(
            root_path,
            hub.id(),
            Arc::new(|| Some(1)),
            sample.clone(),
        )
        .unwrap();
        let face = format!("coglet:{}", SecretKey::generate().public());
        let runtime = Runtime::start(
            root_path,
            &lock,
            kernel,
            &hub,
            Settings {
                paired_device: device.id().to_string(),
                face_coglet: face,
                openai_scope: "openai.inference".into(),
                model: "gpt-5.4".into(),
                cleaner_model: "off".into(),
                web_presence: None,
                cogent: None,
                language: None,
                tts_endpoint,
                llm_endpoint: if llm_endpoint.is_empty() {
                    DEFAULT_LLM_ENDPOINT.into()
                } else {
                    llm_endpoint
                },
            },
            sample,
            Some("fixture-openai-key".into()),
        )
        .await
        .unwrap();

        let mut computer = UnixStream::connect(root_path.join("domains.sock"))
            .await
            .unwrap();
        socket::write(
            &mut computer,
            &json!({"kind":"register", "domain":"computer", "device":hub.id().to_string(), "match_rules":[]}),
        )
        .await
        .unwrap();
        assert_eq!(socket::read(&mut computer).await.unwrap()["kind"], "registered");

        let mut minecraft = UnixStream::connect(root_path.join("domains.sock"))
            .await
            .unwrap();
        socket::write(
            &mut minecraft,
            &json!({"kind":"register", "domain":"minecraft", "device":hub.id().to_string(), "match_rules":[{"app_bundle_id":"net.minecraft"}]}),
        )
        .await
        .unwrap();
        assert_eq!(socket::read(&mut minecraft).await.unwrap()["kind"], "registered");

        let service = runtime.face.clone();
        let hub_accept = hub.clone();
        let accept = tokio::spawn(async move {
            service
                .serve_connection(hub_accept.accept().await.unwrap().await.unwrap())
                .await;
        });
        let addr = iroh::EndpointAddr::from_parts(
            hub.id(),
            hub.addr().ip_addrs().map(|a| iroh::TransportAddr::Ip(*a)),
        );
        let mut c = Conversation::connect_offering(&device, addr, &OFFER_V4)
            .await
            .unwrap();
        assert_eq!(c.version, VERSION_V4);
        loop {
            if matches!(c.next().await.unwrap(), Message::PresenceUpdate { .. }) {
                break;
            }
        }

        // Emit 2 unfocused proactive updates from Minecraft.
        for (seq, text) in [(1, "Creeper near base"), (2, "Stopped mining")] {
            socket::write(
                &mut minecraft,
                &json!({
                    "kind": "proactive",
                    "event": {
                        "kind": "minecraft.update",
                        "seq": seq,
                        "logical_time": seq,
                        "correlation_id": "b".repeat(32),
                        "payload": {"kind": "speech", "text": text}
                    }
                }),
            )
            .await
            .unwrap();
        }
        loop {
            match c.next().await.unwrap() {
                Message::PresenceUpdate { pending_updates, .. }
                    if pending_updates.len() == 1 && pending_updates[0].count == 2 =>
                {
                    break;
                }
                Message::PresenceUpdate { .. } => {}
                other => panic!("unexpected proactive frame while unfocused: {other:?}"),
            }
        }

        // Disconnect Minecraft before clicking bubble to prove post-exit click-to-hear + grounding!
        drop(minecraft);

        // 1) Invalid domain ("computer") is rejected at the wire boundary before framing.
        assert!(
            conversation::write(
                &mut c.send,
                &Message::ConsumeDomainUpdates {
                    domain: "computer".into(),
                    turn_id: "invalid-computer".into(),
                },
            )
            .await
            .is_err()
        );

        // 2) Click "M" bubble -> wait for bubble-clear PresenceUpdate([]) AND first SpeechAudio frame,
        //    then immediately barge in with ConversationCancel!
        conversation::write(
            &mut c.send,
            &Message::ConsumeDomainUpdates {
                domain: "minecraft".into(),
                turn_id: "consume-barge".into(),
            },
        )
        .await
        .unwrap();
        let mut saw_bubble_cleared = false;
        let mut saw_first_audio = false;
        while !(saw_bubble_cleared && saw_first_audio) {
            match c.next().await.unwrap() {
                Message::PresenceUpdate { pending_updates, .. } => {
                    if pending_updates.is_empty() {
                        saw_bubble_cleared = true;
                    }
                }
                Message::SpeechAudio { turn_id, .. } if turn_id == "consume-barge" => {
                    saw_first_audio = true;
                }
                other => panic!("unexpected frame before barge-in: {other:?}"),
            }
        }
        conversation::write(
            &mut c.send,
            &Message::ConversationCancel {
                turn_id: "consume-barge".into(),
            },
        )
        .await
        .unwrap();
        loop {
            match c.next().await.unwrap() {
                Message::ConversationError { turn_id } if turn_id == "consume-barge" => break,
                Message::SpeechAudio { turn_id, .. } if turn_id == "consume-barge" => {}
                Message::PresenceUpdate { .. } => {}
                other => panic!("expected ConversationError after barge-in, got {other:?}"),
            }
        }

        // 3) Follow-up Computer turn after mid-readout barge-in STILL has both consumed updates in Planner::with_domain_updates!
        conversation::write(
            &mut c.send,
            &Message::ConversationTurn {
                text: "What did Minecraft say?".into(),
                turn_id: "followup-after-barge".into(),
                source: Source::Text,
                focus_seq: None,
            },
        )
        .await
        .unwrap();
        let mut followup_reply = None;
        loop {
            match c.next().await.unwrap() {
                Message::SpeechReply { turn_id, text, .. } if turn_id == "followup-after-barge" => {
                    followup_reply = Some(text);
                }
                Message::TurnDone { turn_id } if turn_id == "followup-after-barge" => break,
                Message::PresenceUpdate { .. } => {}
                other => panic!("unexpected follow-up frame: {other:?}"),
            }
        }
        assert_eq!(
            followup_reply.as_deref(),
            Some("Minecraft reported a creeper and stopped mining.")
        );

        // 4) Empty / double-click ConsumeDomainUpdates (0 remaining unread updates) speaks
        //    "No new updates from Minecraft." and always terminates with TurnDone!
        conversation::write(
            &mut c.send,
            &Message::ConsumeDomainUpdates {
                domain: "minecraft".into(),
                turn_id: "consume-empty".into(),
            },
        )
        .await
        .unwrap();
        let mut empty_reply = None;
        loop {
            match c.next().await.unwrap() {
                Message::SpeechReply { turn_id, text, .. } if turn_id == "consume-empty" => {
                    empty_reply = Some(text);
                }
                Message::TurnDone { turn_id } if turn_id == "consume-empty" => break,
                Message::PresenceUpdate { .. } => {}
                other => panic!("unexpected empty-consume frame: {other:?}"),
            }
        }
        assert_eq!(
            empty_reply.as_deref(),
            Some("No new updates from Minecraft.")
        );

        llm_task.await.unwrap();
        tts_task.await.unwrap();
        c.connection.close(0u32.into(), b"done");
        drop(computer);
        accept.await.unwrap();
        runtime.shutdown().await;
        device.close().await;
        hub.close().await;
    })
    .await
    .expect("consume_updates test timed out");
}
