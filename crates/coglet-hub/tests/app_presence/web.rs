//! Web pages in presence (ADR-0079), from Cogora's stream to the device, without any
//! extension. A local server stands in for Cogora.
use base64::Engine;
use coglet_hub::{
    Kernel,
    app_presence::{AppPresenceBackend, clock, cogent::Settings, web},
    face_presence::{FacePairing, FacePresenceService, PresenceBackend},
};
use coglet_proto::conversation::{self, Conversation, Message, OFFER_V6, OFFER_V7, PresenceSite};
use iroh::{Endpoint, RelayMode, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::mpsc,
};

fn png(side: u32) -> String {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    bytes.extend_from_slice(&side.to_be_bytes());
    bytes.extend_from_slice(&side.to_be_bytes());
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn page(site: &str) -> Value {
    json!({"site": site, "name": "Example", "icon": png(64), "visible": true, "focused": true,
        "focused_ms": 0, "browser": "chrome", "platform": "mac", "here": true, "later": 1})
}

fn with(mut page: Value, key: &str, value: Value) -> Value {
    page[key] = value;
    page
}

async fn backend(root: &std::path::Path) -> (Arc<AppPresenceBackend>, iroh::EndpointId) {
    let host = SecretKey::generate().public();
    let sample = clock::resume(root).unwrap();
    let kernel =
        Kernel::open_with_presence_clock(root, host, Arc::new(|| Some(1)), sample.clone()).unwrap();
    let face = format!("coglet:{}", SecretKey::generate().public());
    let backend = Arc::new(AppPresenceBackend::new(kernel, &face, sample).unwrap());
    backend.init_or_upsert_face(host).await.unwrap();
    backend
        .connect_domain("computer".into(), host, vec![])
        .await
        .unwrap();
    (backend, host)
}

fn origin(backend: &AppPresenceBackend) -> Option<String> {
    backend.focus().site.map(|site| site.origin)
}

async fn set(backend: &AppPresenceBackend, pages: &[Value]) -> Option<String> {
    let pages = serde_json::from_value(json!(pages)).unwrap();
    backend.set_pages(pages).await.unwrap();
    origin(backend)
}

#[tokio::test]
async fn only_the_page_on_this_screen_is_present() {
    let root = tempfile::tempdir().unwrap();
    let (backend, _) = backend(root.path()).await;
    backend.set_face_present(true, "test").await.unwrap();
    let computer = backend.get_snapshot().present;
    let a = "https://a.example";
    backend
        .foreground(1, "com.apple.finder".into())
        .await
        .unwrap();
    assert_eq!(set(&backend, &[page(a)]).await, None, "no browser in front");
    backend
        .foreground(2, "com.google.Chrome".into())
        .await
        .unwrap();
    assert_eq!(set(&backend, &[page(a)]).await.as_deref(), Some(a));
    assert_eq!(backend.get_snapshot().present.len(), computer.len());
    assert_eq!(backend.focus().active_app, "computer");

    // An ordinary tab, a closed or signed-out page, or an older page that reports nothing.
    for pages in [vec![with(page(a), "visible", json!(false))], vec![]] {
        assert_eq!(set(&backend, &pages).await, None);
        assert_eq!(backend.get_snapshot().present, computer);
    }
    for (key, value) in [
        ("focused", json!(false)),
        ("here", json!(false)),
        ("platform", json!("other")),
        ("browser", json!("safari")),
        // Left focused on another computer long before.
        ("focused_ms", json!(60_000)),
        ("site", json!("http://a.example")),
    ] {
        assert_eq!(
            set(&backend, &[with(page(a), key, value)]).await,
            None,
            "{key}"
        );
    }

    // Two integrated pages: the focused one counts, and two that claim it count as none.
    let b = page("https://b.example");
    let behind = with(page(a), "focused", json!(false));
    assert_eq!(
        set(&backend, &[behind, b.clone()]).await.as_deref(),
        Some("https://b.example")
    );
    assert_eq!(set(&backend, &[page(a), b]).await, None);

    // What is not a small PNG is not passed on.
    for icon in [
        png(4096),
        "PHN2Zz4=".into(),
        "https://a.example/i.png".into(),
    ] {
        set(&backend, &[with(page(a), "icon", json!(icon))]).await;
        assert_eq!(backend.focus().site.unwrap().icon, None);
    }

    // The person switches away, and back to the browser.
    backend
        .foreground(3, "com.apple.finder".into())
        .await
        .unwrap();
    assert_eq!(origin(&backend), None);
    assert_eq!(backend.get_snapshot().present, computer);
    backend
        .foreground(4, "com.google.Chrome".into())
        .await
        .unwrap();
    assert_eq!(origin(&backend), None, "the old list is forgotten");
}

/// Stands in for Cogora: answers one request with `status`, then sends what it is given.
async fn cogora(status: &'static str) -> (String, mpsc::Receiver<String>, mpsc::Sender<Value>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (asked, requests) = mpsc::channel(4);
    let (send, mut pages) = mpsc::channel::<Value>(4);
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut head = vec![0; 4096];
        let read = stream.read(&mut head).await.unwrap();
        let head = String::from_utf8_lossy(&head[..read]).into_owned();
        asked.send(head).await.unwrap();
        let head = format!("HTTP/1.1 {status}\r\ncontent-type: text/event-stream\r\n\r\n");
        stream.write_all(head.as_bytes()).await.unwrap();
        while let Some(pages) = pages.recv().await {
            let event = format!(": ping\n\ndata: {}\n\n", json!({"pages": pages}));
            stream.write_all(event.as_bytes()).await.unwrap();
        }
    });
    (url, requests, send)
}

fn settings(root: &std::path::Path, url: String) -> Settings {
    let tool = root.join("cloudflared");
    std::fs::write(&tool, "#!/bin/sh\necho aa.bb.cc\n").unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
    Settings {
        cloudflared: tool,
        url,
    }
}

async fn next_site(conversation: &mut Conversation) -> Option<PresenceSite> {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(10), conversation.next())
            .await
            .expect("a site update")
            .expect("a connection");
        if let Message::SitePresence { site, .. } = message {
            return site;
        }
    }
}

#[tokio::test]
async fn the_device_hears_of_the_site_from_cogoras_stream_until_the_page_closes() {
    let root = tempfile::tempdir().unwrap();
    let (backend, _) = backend(root.path()).await;
    let endpoint = || async {
        Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .bind()
            .await
            .unwrap()
    };
    let (host, device) = (endpoint().await, endpoint().await);
    host.set_alpns(vec![conversation::ALPN.to_vec()]);
    let pairing = FacePairing {
        hub: host.id().to_string(),
        device: device.id().to_string(),
        addresses: host.addr().ip_addrs().map(|a| a.to_string()).collect(),
    };
    let (face, mut inbound) = FacePresenceService::start_with_versions(
        backend.clone(),
        device.id(),
        pairing,
        None,
        &OFFER_V7,
    )
    .await
    .unwrap();
    backend.set_handle(face.handle());
    let accept = face.clone();
    let serving = host.clone();
    tokio::spawn(async move {
        while let Some(incoming) = serving.accept().await {
            let face = accept.clone();
            tokio::spawn(async move { face.serve_connection(incoming.await.unwrap()).await });
        }
    });
    let (url, mut requests, send) = cogora("200 OK").await;
    let watching = tokio::spawn(web::watch(backend.clone(), settings(root.path(), url)));
    let mut app = Conversation::connect_offering(&device, host.addr(), &OFFER_V7)
        .await
        .unwrap();
    assert_eq!(app.version, conversation::VERSION_V7);
    tokio::time::timeout(Duration::from_secs(10), async {
        while !backend.get_snapshot().face_present {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        requests.try_recv().is_err(),
        "nothing is asked without a browser"
    );

    // Queue an observation from the old attachment before replacing it. Do not
    // consume until attach has reset the backend, exercising the runtime queue boundary.
    let observe = Message::ForegroundChanged {
        seq: 1,
        app_bundle_id: "com.google.Chrome".into(),
        app_name: "Chrome".into(),
        executable_name: "Chrome".into(),
        process_tag: None,
    };
    conversation::write(&mut app.send, &observe).await.unwrap();
    let queued = tokio::time::timeout(Duration::from_secs(5), inbound.recv())
        .await
        .unwrap()
        .unwrap();
    let old_generation = face.handle().generation();
    let replacement = Conversation::connect_offering(&device, host.addr(), &OFFER_V7)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while face.handle().generation() == old_generation {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let handle = face.handle();
    // Both stale and current events take exactly the production consumer path.
    async fn apply(
        handle: &coglet_hub::face_presence::FaceHandle,
        backend: &AppPresenceBackend,
        event: coglet_hub::face_presence::FaceInbound,
    ) {
        let coglet_hub::face_presence::FaceInbound::ForegroundChanged {
            generation,
            seq,
            app_bundle_id,
            app_name,
            ..
        } = event
        else {
            panic!("foreground event")
        };
        handle
            .foreground_changed(backend, generation, seq, app_bundle_id, app_name)
            .await
            .unwrap();
    }
    apply(&handle, &backend, queued).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(200), requests.recv())
            .await
            .is_err(),
        "old queued observation must not open the stream"
    );
    assert_eq!(origin(&backend), None);
    app = replacement;
    conversation::write(&mut app.send, &observe).await.unwrap();
    let current = tokio::time::timeout(Duration::from_secs(5), inbound.recv())
        .await
        .unwrap()
        .unwrap();
    apply(&handle, &backend, current).await;
    let request = requests.recv().await.unwrap();
    assert!(request.starts_with("GET /v1/runtimes/pages "), "{request}");
    assert!(request.contains("cf-access-token: aa.bb.cc"), "{request}");
    send.send(json!([page("https://a.example")])).await.unwrap();
    let site = next_site(&mut app).await.unwrap();
    assert_eq!(site.origin, "https://a.example");
    assert_eq!(site.name.as_deref(), Some("Example"));
    assert_eq!(site.icon, Some(png(64)));
    send.send(json!([])).await.unwrap();
    assert_eq!(next_site(&mut app).await, None);

    send.send(json!([page("https://a.example")])).await.unwrap();
    assert!(next_site(&mut app).await.is_some());
    drop(send); // Cogora goes away.
    assert_eq!(next_site(&mut app).await, None);

    // An older app gets no frame that it could not read.
    let session = backend.computer_session();
    app.connection.close(0u32.into(), b"done");
    watching.abort();
    let _ = watching.await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while backend.get_snapshot().face_present {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let mut old = Conversation::connect_offering(&device, host.addr(), &OFFER_V6)
        .await
        .unwrap();
    assert_eq!(old.version, conversation::VERSION_V6);
    tokio::time::timeout(Duration::from_secs(10), async {
        while !backend.get_snapshot().face_present || backend.computer_session() == session {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    backend
        .foreground(1, "com.google.Chrome".into())
        .await
        .unwrap();
    assert!(set(&backend, &[page("https://a.example")]).await.is_some());
    while let Ok(message) = tokio::time::timeout(Duration::from_millis(500), old.next()).await {
        let message = message.expect("a connection");
        assert!(
            !matches!(message, Message::SitePresence { .. }),
            "{message:?}"
        );
    }
}

#[tokio::test]
async fn an_older_cogora_changes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let (backend, _) = backend(root.path()).await;
    backend.set_face_present(true, "test").await.unwrap();
    let (url, mut requests, _send) = cogora("404 Not Found").await;
    let watching = tokio::spawn(web::watch(backend.clone(), settings(root.path(), url)));
    backend
        .foreground(1, "com.apple.Safari".into())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), requests.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(origin(&backend), None);
    watching.abort();
}

#[tokio::test]
async fn detach_forgets_sites_and_never_resumes_without_new_foreground() {
    let root = tempfile::tempdir().unwrap();
    let (backend, _) = backend(root.path()).await;
    backend.set_face_present(true, "test").await.unwrap();
    backend
        .foreground(1, "com.google.Chrome".into())
        .await
        .unwrap();
    assert!(
        set(&backend, &[page("https://ephemeral.example")])
            .await
            .is_some()
    );
    backend.set_face_present(false, "detach").await.unwrap();
    assert_eq!(set(&backend, &[page("https://late.example")]).await, None);
    backend
        .foreground(2, "com.google.Chrome".into())
        .await
        .unwrap();
    backend.set_face_present(true, "reattach").await.unwrap();
    assert_eq!(origin(&backend), None);
    assert_eq!(set(&backend, &[page("https://late.example")]).await, None);
    backend
        .foreground(1, "com.google.Chrome".into())
        .await
        .unwrap();
    assert!(
        set(&backend, &[page("https://fresh.example")])
            .await
            .is_some()
    );
    backend.set_face_present(false, "done").await.unwrap();
    // Including SQLite WAL and CAS: neither the site nor its would-be member hash is saved.
    fn inspect(path: &std::path::Path) {
        if path.is_dir() {
            for entry in std::fs::read_dir(path).unwrap() {
                inspect(&entry.unwrap().path());
            }
        } else {
            let bytes = std::fs::read(path).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            for host in ["ephemeral", "late", "fresh"] {
                let origin = format!("https://{host}.example");
                let hash = AppPresenceBackend::domain_id(&format!("web:{origin}"));
                assert!(!text.contains(&origin), "{}", path.display());
                assert!(
                    !text.contains(hash.trim_start_matches("coglet:")),
                    "{}",
                    path.display()
                );
            }
        }
    }
    inspect(root.path());
}

#[tokio::test]
async fn detach_closes_stream_and_cancels_reconnect() {
    let root = tempfile::tempdir().unwrap();
    let (backend, _) = backend(root.path()).await;
    backend.set_face_present(true, "test").await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (opened, opening) = tokio::sync::oneshot::channel();
    let (closed, closing) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut bytes = [0; 4096];
        assert!(stream.read(&mut bytes).await.unwrap() > 0);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n")
            .await
            .unwrap();
        opened.send(()).unwrap();
        assert_eq!(
            stream.read(&mut bytes).await.unwrap(),
            0,
            "detach closes HTTP stream"
        );
        closed.send(()).unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(3), listener.accept())
                .await
                .is_err(),
            "no retry while detached or reattached without foreground"
        );
    });
    let watching = tokio::spawn(web::watch(backend.clone(), settings(root.path(), url)));
    backend
        .foreground(1, "com.google.Chrome".into())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), opening)
        .await
        .unwrap()
        .unwrap();
    backend.set_face_present(false, "detach").await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), closing)
        .await
        .unwrap()
        .unwrap();
    backend.set_face_present(true, "reattach").await.unwrap();
    assert_eq!(origin(&backend), None);
    server.await.unwrap();
    watching.abort();
}
