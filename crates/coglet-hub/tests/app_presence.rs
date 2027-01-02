use coglet_hub::{
    Kernel,
    app_presence::{AppPresenceBackend, MatchRule, clock},
    face_presence::PresenceBackend,
};
#[path = "app_presence/apps.rs"]
mod apps;
#[path = "app_presence/bridges.rs"]
mod bridges;
#[path = "app_presence/bubbles.rs"]
mod bubbles;
#[path = "app_presence/chrome.rs"]
mod chrome;
#[path = "app_presence/hermetic.rs"]
mod hermetic;
#[path = "app_presence/place_wire.rs"]
mod place_wire;
#[path = "app_presence/places.rs"]
mod places;
#[path = "app_presence/progress.rs"]
mod progress;
#[path = "app_presence/retention.rs"]
mod retention;
#[path = "app_presence/web.rs"]
mod web;
use iroh::SecretKey;
use std::sync::Arc;

#[tokio::test]
async fn mindustry_badge_requires_a_connected_domain_matching_foreground() {
    let root = tempfile::tempdir().unwrap();
    let host = SecretKey::generate().public();
    let sample = clock::resume(root.path()).unwrap();
    let kernel =
        Kernel::open_with_presence_clock(root.path(), host, Arc::new(|| Some(1)), sample.clone())
            .unwrap();
    let backend = AppPresenceBackend::new(
        kernel,
        &format!("coglet:{}", SecretKey::generate().public()),
        sample,
    )
    .unwrap();
    backend.init_or_upsert_face(host).await.unwrap();
    backend
        .connect_domain("computer".into(), host, vec![])
        .await
        .unwrap();
    backend.foreground(1, "mindustry.mac".into()).await.unwrap();
    assert_eq!(backend.focus().active_app, "computer");
    assert_eq!(backend.focus().badge, None);
    backend
        .connect_domain(
            "mindustry".into(),
            host,
            vec![
                MatchRule {
                    app_bundle_id: "mindustry.mac".into(),
                },
                MatchRule {
                    app_bundle_id: "java:mindustry-client".into(),
                },
            ],
        )
        .await
        .unwrap();
    for (seq, bundle) in [(2, "mindustry.mac"), (3, "java:mindustry-client")] {
        backend.foreground(seq, bundle.into()).await.unwrap();
        assert_eq!(backend.focus().active_app, "mindustry");
        assert_eq!(
            backend.focus().badge,
            Some(coglet_proto::conversation::PresenceBadge {
                symbol: "M".into(),
                label: "Mindustry".into(),
            })
        );
    }
    backend
        .foreground(4, "com.apple.finder".into())
        .await
        .unwrap();
    assert_eq!(backend.focus().active_app, "computer");
    assert_eq!(backend.focus().badge, None);
}

#[tokio::test]
async fn craftmax_routes_to_minecraft_while_softmax_face_preserves_focus() {
    let excluded = [
        "com.softmax.app",
        "com.softmax.app.proof",
        "COM.SOFTMAX.APP",
        "COM.SOFTMAX.APP.PROOF",
        "com.softmax.app.helper.nested",
    ];
    for bundle in excluded {
        assert!(
            !MatchRule {
                app_bundle_id: bundle.into()
            }
            .valid(),
            "{bundle}"
        );
    }
    for bundle in ["com.softmax.craftmax.workspace", "com.softmax.application"] {
        assert!(
            MatchRule {
                app_bundle_id: bundle.into()
            }
            .valid(),
            "{bundle}"
        );
    }

    let root = tempfile::tempdir().unwrap();
    let host = SecretKey::generate().public();
    let sample = clock::resume(root.path()).unwrap();
    let kernel =
        Kernel::open_with_presence_clock(root.path(), host, Arc::new(|| Some(1)), sample.clone())
            .unwrap();
    let backend = AppPresenceBackend::new(
        kernel,
        &format!("coglet:{}", SecretKey::generate().public()),
        sample,
    )
    .unwrap();
    backend.init_or_upsert_face(host).await.unwrap();
    backend
        .connect_domain("computer".into(), host, vec![])
        .await
        .unwrap();
    backend
        .connect_domain(
            "minecraft".into(),
            host,
            vec![MatchRule {
                app_bundle_id: "com.softmax.craftmax.workspace".into(),
            }],
        )
        .await
        .unwrap();
    backend.set_face_present(true, "attach").await.unwrap();
    let mut seq = 0;
    for bundle in ["com.apple.finder", "com.softmax.craftmax.workspace"] {
        seq += 1;
        backend
            .foreground_with_name(
                seq,
                bundle.into(),
                if bundle == "com.apple.finder" {
                    "Finder"
                } else {
                    "Minecraft"
                }
                .into(),
            )
            .await
            .unwrap();
        let expected = backend.focus();
        let pinned = backend.route_with_context(Some(seq)).unwrap();
        let epoch = backend.computer_session();
        backend.record_domain_turn("minecraft", epoch, "clear tree", Some("done"));
        assert!(!backend.domain_recent_turns("minecraft").is_empty());
        assert_eq!(
            expected.active_app,
            if bundle == "com.apple.finder" {
                "computer"
            } else {
                "minecraft"
            }
        );
        assert_eq!(
            expected.badge,
            if bundle == "com.apple.finder" {
                None
            } else {
                Some(coglet_proto::conversation::PresenceBadge {
                    symbol: "M".into(),
                    label: "Minecraft".into(),
                })
            }
        );
        assert_eq!(backend.route(Some(seq)).unwrap(), expected.active_app);
        for face_bundle in excluded {
            seq += 1;
            backend.foreground(seq, face_bundle.into()).await.unwrap();
            assert_eq!(backend.focus(), expected, "{face_bundle}");
            assert_eq!(backend.route_with_context(Some(seq)).unwrap(), pinned);
            assert_eq!(backend.route(Some(seq)).unwrap(), expected.active_app);
        }
    }
    seq += 1;
    backend
        .foreground(seq, "com.apple.finder".into())
        .await
        .unwrap();
    assert_eq!(backend.focus().active_app, "computer");
    assert_eq!(backend.focus().badge, None);
    assert!(!backend.domain_recent_turns("minecraft").is_empty());
    let old = backend.computer_session();
    backend.set_face_present(true, "replacement").await.unwrap();
    assert!(backend.domain_recent_turns("minecraft").is_empty());
    backend.record_domain_turn("minecraft", old, "stale", None);
    assert!(backend.domain_recent_turns("minecraft").is_empty());
    backend.record_domain_turn(
        "minecraft",
        backend.computer_session(),
        &"é".repeat(3000),
        None,
    );
    assert!(backend.domain_recent_turns("minecraft")[0].len() <= 4096);
    backend.set_face_present(false, "detach").await.unwrap();
    assert!(backend.domain_recent_turns("minecraft").is_empty());
}

#[tokio::test]
async fn rapid_foreground_drains_and_stale_focus_fails_closed() {
    let root = tempfile::tempdir().unwrap();
    let host = SecretKey::generate().public();
    let sample = clock::resume(root.path()).unwrap();
    let kernel =
        Kernel::open_with_presence_clock(root.path(), host, Arc::new(|| Some(1)), sample.clone())
            .unwrap();
    let backend = AppPresenceBackend::new(
        kernel.clone(),
        &format!("coglet:{}", SecretKey::generate().public()),
        sample,
    )
    .unwrap();
    backend.init_or_upsert_face(host).await.unwrap();
    backend
        .connect_domain("computer".into(), host, vec![])
        .await
        .unwrap();
    backend
        .connect_domain(
            "minecraft".into(),
            host,
            vec![MatchRule {
                app_bundle_id: "net.minecraft".into(),
            }],
        )
        .await
        .unwrap();
    backend.set_face_present(true, "test attach").await.unwrap();
    for seq in 1..=180 {
        backend
            .foreground(
                seq,
                if seq % 2 == 0 {
                    "net.minecraft"
                } else {
                    "com.apple.finder"
                }
                .into(),
            )
            .await
            .unwrap();
        assert!(kernel.presence_pending_outbox().await.unwrap().is_empty());
        assert_eq!(
            backend.route(Some(seq)).unwrap(),
            if seq % 2 == 0 {
                "minecraft"
            } else {
                "computer"
            }
        );
        assert_eq!(backend.focus().badge.is_some(), seq % 2 == 0);
    }
    assert!(backend.route(Some(1)).is_err());
    backend.disconnect_domain("minecraft").await.unwrap();
    assert_eq!(
        backend.route(Some(180)).unwrap_err(),
        "Minecraft disconnected"
    );
    assert_eq!(backend.route(None).unwrap(), "computer");
    // watch coalesces rapid detach/attach; session generation must not.
    let mut published = backend.subscribe();
    published.borrow_and_update();
    let session = backend.computer_session();
    backend.set_face_present(false, "detach").await.unwrap();
    backend.set_face_present(true, "reattach").await.unwrap();
    assert!(published.borrow_and_update().face_present);
    assert_ne!(backend.computer_session(), session);
    let session = backend.computer_session();
    backend
        .set_face_present(true, "replacement connection")
        .await
        .unwrap();
    assert_ne!(backend.computer_session(), session);
}

// Pause a transition after focus mutates but before SQLite commits. Readers
// must retain the old matching pair rather than combine old presence/new focus.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn app_presence_publication_keeps_focus_with_committed_snapshot() {
    use std::sync::{
        Barrier,
        atomic::{AtomicBool, Ordering},
    };
    let root = tempfile::tempdir().unwrap();
    let host = SecretKey::generate().public();
    let sample = clock::resume(root.path()).unwrap();
    let kernel =
        Kernel::open_with_presence_clock(root.path(), host, Arc::new(|| Some(1)), sample.clone())
            .unwrap();
    let paused = Arc::new(AtomicBool::new(false));
    let entered = Arc::new(Barrier::new(2));
    let release = Arc::new(Barrier::new(2));
    let gate = {
        let (paused, entered, release) = (paused.clone(), entered.clone(), release.clone());
        Arc::new(move || {
            if paused.swap(false, Ordering::SeqCst) {
                entered.wait();
                release.wait();
            }
            sample()
        })
    };
    let face = format!("coglet:{}", SecretKey::generate().public());
    let backend = Arc::new(AppPresenceBackend::new(kernel, &face, gate).unwrap());
    backend.init_or_upsert_face(host).await.unwrap();
    backend
        .connect_domain("computer".into(), host, vec![])
        .await
        .unwrap();
    backend
        .connect_domain(
            "minecraft".into(),
            host,
            vec![MatchRule {
                app_bundle_id: "net.minecraft".into(),
            }],
        )
        .await
        .unwrap();
    backend.set_face_present(true, "attach").await.unwrap();
    let mut published = backend.subscribe_app_presence();
    let before = published.borrow_and_update().clone();
    assert_eq!(before.1, "computer");
    paused.store(true, Ordering::SeqCst);
    let writer = {
        let backend = backend.clone();
        tokio::spawn(async move {
            backend.foreground(1, "net.minecraft".into()).await.unwrap();
        })
    };
    tokio::task::spawn_blocking(move || entered.wait())
        .await
        .unwrap();
    let pending_focus = backend.focus().active_app;
    let during = published.borrow().clone();
    let changed_early = published.has_changed().unwrap();
    // Always release the writer before asserting, including on regression.
    release.wait();
    writer.await.unwrap();
    assert_eq!(pending_focus, "minecraft");
    assert_eq!(during, before);
    assert!(!changed_early);
    published.changed().await.unwrap();
    let (snapshot, app) = published.borrow_and_update().clone();
    assert_eq!(app, "minecraft");
    assert!(snapshot.revision > before.0.revision);
    assert!(
        snapshot
            .present
            .contains(&AppPresenceBackend::domain_id(&app))
    );
    assert!(
        !snapshot
            .present
            .contains(&AppPresenceBackend::domain_id("computer"))
    );
    backend.set_face_present(false, "detach").await.unwrap();
    let (absent, app) = published.borrow_and_update().clone();
    assert!(!absent.face_present);
    assert!(absent.present.is_empty());
    // Detach invalidates the observation source, including its foreground display.
    assert_eq!(app, "computer");
    backend
        .foreground(2, "com.apple.finder".into())
        .await
        .unwrap();
    let (absent, app) = published.borrow_and_update().clone();
    assert!(!absent.face_present);
    assert!(absent.present.is_empty());
    assert_eq!(app, "computer");
}

#[test]
fn durable_clock_resumes_epoch_and_last_sample() {
    let root = tempfile::tempdir().unwrap();
    let host = SecretKey::generate().public();
    let sample = clock::resume(root.path()).unwrap();
    let first = sample().unwrap();
    let kernel =
        Kernel::open_with_presence_clock(root.path(), host, Arc::new(|| Some(1)), sample).unwrap();
    drop(kernel);
    let db = rusqlite::Connection::open(root.path().join("kernel.db")).unwrap();
    db.execute("UPDATE presence_clock SET last_ms='9000' WHERE id=1", [])
        .unwrap();
    let next = clock::resume(root.path()).unwrap()().unwrap();
    assert_eq!(first.epoch, next.epoch);
    assert!(next.ms >= 9000);
    let kernel = Kernel::open_with_presence_clock(
        root.path(),
        host,
        Arc::new(|| Some(1)),
        clock::resume(root.path()).unwrap(),
    )
    .unwrap();
    drop(kernel);
}
#[tokio::test]
async fn absent_proactive_is_held_then_checked_in() {
    let root = tempfile::tempdir().unwrap();
    let host = SecretKey::generate().public();
    let sample = clock::resume(root.path()).unwrap();
    let kernel =
        Kernel::open_with_presence_clock(root.path(), host, Arc::new(|| Some(1)), sample.clone())
            .unwrap();
    let backend = AppPresenceBackend::new(
        kernel.clone(),
        &format!("coglet:{}", SecretKey::generate().public()),
        sample,
    )
    .unwrap();
    backend.init_or_upsert_face(host).await.unwrap();
    backend
        .connect_domain(
            "minecraft".into(),
            host,
            vec![MatchRule {
                app_bundle_id: "net.minecraft".into(),
            }],
        )
        .await
        .unwrap();
    backend.set_face_present(true, "attach").await.unwrap();
    let event = serde_json::json!({"source":AppPresenceBackend::domain_id("minecraft"),"kind":"minecraft.update","seq":1,"logical_time":1,"payload":{"text":"Ready"},"correlation_id":"a".repeat(32)});
    backend.proactive("minecraft", event).await.unwrap();
    let db = rusqlite::Connection::open(root.path().join("kernel.db")).unwrap();
    let held: i64 = db
        .query_row("SELECT count(*) FROM presence_holds", [], |r| r.get(0))
        .unwrap();
    assert_eq!(held, 1);
    for _ in 0..3 {
        backend.tick().await.unwrap();
    }
    assert_eq!(
        db.query_row("SELECT count(*) FROM presence_holds", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        backend.recent_and_held_domain_updates().await.unwrap(),
        vec![("minecraft".into(), "Ready".into())]
    );
    backend.foreground(1, "net.minecraft".into()).await.unwrap();
    let held: i64 = db
        .query_row("SELECT count(*) FROM presence_holds", [], |r| r.get(0))
        .unwrap();
    assert_eq!(held, 0);
    // Without a live Face the check-in must survive foreground changes and
    // cadence retries, rather than acknowledging an unheard summary.
    let pending = kernel.presence_pending_outbox().await.unwrap();
    assert!(pending.iter().any(|e| {
        e.request["params"]["held"]
            .as_array()
            .is_some_and(|h| !h.is_empty())
    }));
    backend.tick().await.unwrap();
    assert_eq!(
        kernel.presence_pending_outbox().await.unwrap().len(),
        pending.len()
    );
    // Wire turn IDs are opaque strings; durable attention uses a canonical
    // correlation ID and must accept the same ID at start and end.
    backend
        .attention_call("minecraft", "face-turn-not-hex", false)
        .await
        .unwrap();
    backend
        .attention_call("minecraft", "face-turn-not-hex", true)
        .await
        .unwrap();
}
#[test]
fn inherited_secret_and_mock_computer_tool_execution() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    use serde_json::json;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        os::fd::IntoRawFd,
    };
    let (mut producer, consumer) = std::os::unix::net::UnixStream::pair().unwrap();
    producer.write_all(b"offline-fixture-key").unwrap();
    drop(producer);
    let key = coglet_hub::app_presence::secrets::read_fd(consumer.into_raw_fd()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        for tool in [true, false] {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut raw = Vec::new();
            let header = loop {
                let mut b = [0];
                stream.read_exact(&mut b).unwrap();
                raw.push(b[0]);
                if raw.ends_with(b"\r\n\r\n") {
                    break String::from_utf8(raw.clone()).unwrap();
                }
                assert!(raw.len() < 8192);
            };
            assert!(
                header
                    .to_lowercase()
                    .contains("authorization: bearer offline-fixture-key")
            );
            let len = header
                .lines()
                .find_map(|l| {
                    l.to_lowercase()
                        .strip_prefix("content-length: ")
                        .and_then(|n| n.parse::<usize>().ok())
                })
                .unwrap();
            let mut body = vec![0; len];
            stream.read_exact(&mut body).unwrap();
            let request: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(request["model"], "gpt-5.4");
            let message = if tool {
                json!({"role":"assistant","content":null,"tool_calls":[{"id":"call-1","type":"function","function":{"name":"screen_active_window","arguments":"{}"}}]})
            } else {
                let result = request["messages"].as_array().unwrap().last().unwrap();
                assert_eq!(result["role"], "tool");
                assert_eq!(result["tool_call_id"], "call-1");
                let content: serde_json::Value =
                    serde_json::from_str(result["content"].as_str().unwrap()).unwrap();
                assert_eq!(content, json!({"app":"Finder"}));
                json!({"role":"assistant","content":"Finder is active."})
            };
            let body = json!({"choices":[{"message":message}]}).to_string();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
        }
    });
    let planner = coglet_llm::computer::Planner::with_endpoint("gpt-5.4".into(), endpoint).unwrap();
    // A cancelled blocking worker must not initiate a provider request or tool.
    assert!(
        planner
            .run_while(
                &key,
                "cancelled",
                &[],
                || false,
                |_, _| { panic!("cancelled turn executed a tool") }
            )
            .is_err()
    );
    let mut executions = 0;
    let result = planner
        .run(
            &key,
            "Which window is active?",
            &[json!({"name":"screen.active_window","parameters":{"type":"object"}})],
            |cap, args| {
                assert_eq!(cap, "screen.active_window");
                assert_eq!(args, json!({}));
                executions += 1;
                Ok(json!({"app":"Finder"}))
            },
        )
        .unwrap();
    assert_eq!(executions, 1);
    assert_eq!(result, "Finder is active.");
    server.join().unwrap();
}

#[tokio::test]
async fn domains_opt_into_authoritative_presence_stream() {
    use coglet_hub::{
        app_presence::{Settings, runtime::Runtime, socket},
        face_presence::DEFAULT_ATTENTION_COGLET_ID,
        operator::socket::StateLock,
    };
    use coglet_proto::conversation::{self, Conversation, Message, VERSION_V3};
    use iroh::{Endpoint, endpoint::presets};
    use serde_json::{Value, json};
    use std::{os::unix::fs::PermissionsExt, time::Duration};
    use tokio::{io::AsyncWriteExt, net::UnixStream, sync::mpsc, time::timeout};

    async fn next(stream: &mut UnixStream) -> Value {
        timeout(Duration::from_secs(5), socket::read(stream))
            .await
            .unwrap()
            .unwrap()
    }
    async fn presence(stream: &mut UnixStream, face: bool, app: &str, members: &[String]) -> Value {
        timeout(Duration::from_secs(5), async {
            loop {
                let frame = socket::read(stream).await.unwrap();
                assert_eq!(frame["kind"], "presence");
                if frame["face_present"] == face && frame["active_app"] == app {
                    let mut actual: Vec<String> =
                        serde_json::from_value(frame["present"].clone()).unwrap();
                    let mut expected = members.to_vec();
                    actual.sort();
                    expected.sort();
                    assert_eq!(actual, expected);
                    assert_eq!(frame["limit"], 4);
                    assert_eq!(frame["attention"], DEFAULT_ATTENTION_COGLET_ID);
                    assert!(frame["revision"].is_u64());
                    return frame;
                }
            }
        })
        .await
        .unwrap()
    }
    async fn foreground(c: &mut Conversation, seq: u64, bundle: &str) {
        conversation::write(
            &mut c.send,
            &Message::ForegroundChanged {
                seq,
                app_bundle_id: bundle.into(),
                app_name: bundle.into(),
                executable_name: bundle.into(),
                process_tag: None,
            },
        )
        .await
        .unwrap();
    }

    // Keep the socket path short even in deeply nested worker checkouts.
    let root = tempfile::Builder::new()
        .prefix("presence-")
        .tempdir_in(".")
        .unwrap();
    let root_path = std::path::Path::new(root.path().file_name().unwrap());
    std::fs::set_permissions(root_path, std::fs::Permissions::from_mode(0o700)).unwrap();
    let lock = StateLock::acquire(root_path).unwrap();
    let hub = Endpoint::builder(presets::Minimal)
        .alpns(vec![conversation::ALPN.to_vec()])
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
        .unwrap()
        .bind()
        .await
        .unwrap();
    let device = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
        .unwrap()
        .bind()
        .await
        .unwrap();
    let sample = clock::resume(root_path).unwrap();
    let kernel =
        Kernel::open_with_presence_clock(root_path, hub.id(), Arc::new(|| Some(1)), sample.clone())
            .unwrap();
    let face = format!("coglet:{}", SecretKey::generate().public());
    let runtime = Runtime::start(
        root_path,
        &lock,
        kernel,
        &hub,
        Settings {
            paired_device: device.id().to_string(),
            face_coglet: face.clone(),
            openai_scope: "openai.inference".into(),
            model: "gpt-5.4".into(),
            cleaner_model: "off".into(),
            cogent: None,
            web_presence: None,
            language: None,
            tts_endpoint: coglet_hub::app_presence::DEFAULT_TTS_ENDPOINT.into(),
            llm_endpoint: coglet_hub::app_presence::DEFAULT_LLM_ENDPOINT.into(),
        },
        sample,
        None,
    )
    .await
    .unwrap();
    // Aborted probes must be isolated from the listener. In particular, the
    // peer may close before macOS can retrieve LOCAL_PEERCRED.
    for _ in 0..16 {
        let mut probe = UnixStream::connect(root_path.join("domains.sock"))
            .await
            .unwrap();
        probe.shutdown().await.unwrap();
        drop(probe);
    }
    assert!(root_path.join("domains.sock").exists());

    let mut computer = UnixStream::connect(root_path.join("domains.sock"))
        .await
        .unwrap();
    socket::write(&mut computer, &json!({"kind":"register", "domain":"computer", "device":hub.id().to_string(), "match_rules":[]})).await.unwrap();
    assert_eq!(
        next(&mut computer).await,
        json!({"kind":"registered", "domain":"computer"})
    );
    // A persistent reader catches any unsolicited bytes, including initial or
    // transient frames; no timeout ever cancels an in-progress framed read.
    let (tx, mut unexpected) = mpsc::unbounded_channel();
    let computer_reader = tokio::spawn(async move {
        while let Ok(frame) = socket::read(&mut computer).await {
            tx.send(frame).unwrap();
        }
    });
    let mut minecraft = UnixStream::connect(root_path.join("domains.sock"))
        .await
        .unwrap();
    socket::write(&mut minecraft, &json!({"kind":"register", "domain":"minecraft", "device":hub.id().to_string(), "match_rules":[{"app_bundle_id":"net.minecraft"}], "subscribe_presence":true})).await.unwrap();
    assert_eq!(
        next(&mut minecraft).await,
        json!({"kind":"registered", "domain":"minecraft"})
    );
    // The very next frame is the authoritative initial state, not a later push.
    let initial = next(&mut minecraft).await;
    assert_eq!(initial["kind"], "presence");
    assert_eq!(initial["cogent"], format!("hub:{}", hub.id()));
    assert_eq!(initial["attention"], DEFAULT_ATTENTION_COGLET_ID);
    assert_eq!(initial["limit"], 4);
    assert_eq!(initial["face_present"], false);
    assert_eq!(initial["active_app"], "computer");
    assert_eq!(initial["present"], json!([]));
    assert!(initial["revision"].is_u64());

    let service = runtime.face.clone();
    let accept = tokio::spawn(async move {
        service
            .serve_connection(hub.accept().await.unwrap().await.unwrap())
            .await;
    });
    let addr = iroh::EndpointAddr::from_parts(
        runtime.face.handle().pairing().hub.parse().unwrap(),
        runtime
            .face
            .handle()
            .pairing()
            .addresses
            .iter()
            .map(|a| iroh::TransportAddr::Ip(a.parse().unwrap())),
    );
    let mut c = Conversation::connect_offering(&device, addr, &[VERSION_V3])
        .await
        .unwrap();
    let desktop = vec![face.clone(), AppPresenceBackend::domain_id("computer")];
    let game = vec![face, AppPresenceBackend::domain_id("minecraft")];
    let attached = presence(&mut minecraft, true, "computer", &desktop).await;
    assert!(attached["revision"].as_u64().unwrap() > initial["revision"].as_u64().unwrap());
    foreground(&mut c, 1, "net.minecraft").await;
    let focused = presence(&mut minecraft, true, "minecraft", &game).await;
    assert!(focused["revision"].as_u64().unwrap() > attached["revision"].as_u64().unwrap());
    let proactive = json!({
        "kind": "proactive",
        "event": {
            "kind": "minecraft.update", "seq": 1, "logical_time": 1,
            "correlation_id": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "payload": {"kind": "speech", "text": "Build complete!", "final_chunk": true}
        }
    });
    socket::write(&mut minecraft, &proactive).await.unwrap();
    let mut spoke = false;
    loop {
        match timeout(Duration::from_secs(5), c.next())
            .await
            .unwrap()
            .unwrap()
        {
            Message::SpeechReply { text, .. } => {
                assert_eq!(text, "Build complete!");
                spoke = true;
            }
            Message::SpeechAudio { .. } => spoke = true,
            Message::TurnDone { .. } => break,
            Message::PresenceUpdate { .. } => continue,
            other => panic!("unexpected proactive response: {other:?}"),
        }
    }
    assert!(spoke);
    let db = rusqlite::Connection::open(root_path.join("kernel.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM presence_holds", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    foreground(&mut c, 2, "com.apple.finder").await;
    let unfocused = presence(&mut minecraft, true, "computer", &desktop).await;
    assert!(unfocused["revision"].as_u64().unwrap() > focused["revision"].as_u64().unwrap());
    c.connection.close(0u32.into(), b"test disconnect");
    let detached = presence(&mut minecraft, false, "computer", &[]).await;
    assert!(detached["revision"].as_u64().unwrap() > unfocused["revision"].as_u64().unwrap());
    assert!(
        timeout(Duration::from_millis(200), unexpected.recv())
            .await
            .is_err(),
        "legacy computer received an unsolicited frame"
    );
    computer_reader.abort();
    accept.await.unwrap();
    runtime.shutdown().await;
    device.close().await;
}
