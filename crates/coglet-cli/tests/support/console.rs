//! Python/Chromium consumes the real publisher while a real cogletd holds its
//! runtime. Test stimulus travels over authenticated iroh; no snapshot injection.
use super::*;
use coglet_hub::{
    kernel::console::{Settings, run},
    presence::{PresenceConfig, PresenceMember},
};

pub async fn qualify(
    root: &Path,
    router: &Endpoint,
    kernel: &Kernel,
    device_key: &SecretKey,
    target: &str,
    surface: &str,
) {
    let observer = format!("coglet:{}", "33".repeat(32));
    kernel
        .presence_init_cogent(
            target.into(),
            observer.clone(),
            vec![PresenceMember {
                coglet: target.into(),
                device: device_key.public().to_string(),
            }],
            PresenceConfig::default(),
        )
        .await
        .unwrap();
    kernel
        .presence_grant(observer.clone(), None, "presence.get".into())
        .await
        .unwrap();
    let settings = Settings {
        actor: observer.clone(),
        targets: vec![target.into()],
    };
    let publisher = tokio::spawn(run(kernel.clone(), settings.clone(), root.into()));
    let export = root.join("console.json");
    tokio::time::timeout(Duration::from_secs(5), async {
        while !export.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    // A second actual connection of the enrolled device, used as a bounded
    // sensor producer. It does not impersonate a different runtime/actor.
    let endpoint = Endpoint::builder(presets::Minimal)
        .secret_key(device_key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let outgoing = endpoint.connect(router.addr(), ALPN);
    let incoming = async { router.accept().await.unwrap().await.unwrap() };
    let (dc, hc) = tokio::join!(outgoing, incoming);
    let device = Session::new(dc.unwrap(), endpoint.id(), Role::Device).unwrap();
    let hub = Session::new(hc, router.id(), Role::Hub).unwrap();
    let serving = hub.clone();
    let handler = Arc::new(kernel.clone());
    let task = tokio::spawn(async move {
        let _ = serving.serve(handler).await;
    });
    let enrolled=device.request(json!({"method":"hub.enroll","target":null,"correlation_id":"ea".repeat(16),"timeout_ms":1000,"params":{"offer":{"versions":["2.1"]},"invite":null}})).await.unwrap();
    assert_eq!(enrolled["type"], "reply", "{enrolled}");
    let token = kernel.transport_connected(endpoint.id()).await.unwrap();
    let status = result(
        cli(vec![
            "status".into(),
            "--operator-socket".into(),
            root.join("operator.sock").to_str().unwrap().into(),
            "--operation-id".into(),
            "ec".repeat(16),
            "--device".into(),
            device_key.public().to_string(),
            "--target".into(),
            target.into(),
        ])
        .await,
    );
    let health=device.request(json!({"method":"hub.health","target":null,"correlation_id":"eb".repeat(16),"timeout_ms":1000,"params":{"device":endpoint.id().to_string(),"uptime_ms":1,"queue_depth":0,"available_bytes":1000000,"coglets":[{"coglet":target,"status":status["result"]}]}})).await.unwrap();
    assert_eq!(health["type"], "reply", "{health}");
    let event = json!({"source":surface,"kind":"sensor.tick","seq":1,"logical_time":1,"correlation_id":"ee".repeat(16),"payload":{"private":"must-not-export"}});
    let request = json!({"method":"hub.events","target":target,"correlation_id":"ef".repeat(16),"timeout_ms":1000,"params":{"offset":0,"events":[event]}});
    let admitted = device.request(request.clone()).await.unwrap();
    assert_eq!(admitted["result"]["next_offset"], 1, "{admitted}");
    // Consume the actual delivery immediately: the live ring must survive ACK.
    let deliveries = kernel.event_deliveries(target).await.unwrap();
    kernel
        .ack_events(target, deliveries.last().unwrap().0)
        .await
        .unwrap();
    assert!(kernel.events(target).await.unwrap().is_empty());
    let retried = device.request(request).await.unwrap();
    assert_eq!(retried["result"]["next_offset"], 1);
    let snapshot = kernel.console_metadata(settings.clone()).await.unwrap();
    assert_eq!(
        snapshot["targets"][0]["events"].as_array().unwrap().len(),
        1,
        "retry must not animate twice"
    );
    assert!(!snapshot.to_string().contains("must-not-export"));
    let db = rusqlite::Connection::open_with_flags(
        root.join("kernel.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let count = || {
        db.query_row("SELECT count(*) FROM operator_operations", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
    };
    let before = count();
    for _ in 0..5000 {
        kernel.console_metadata(settings.clone()).await.unwrap();
    }
    assert_eq!(
        count(),
        before,
        "automatic observation cannot consume permanent management capacity"
    );
    let python = std::env::var_os("CONSOLE_PYTHON")
        .expect("CONSOLE_PYTHON must select Python with Playwright installed");
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/console/tests/live_browser.py");
    let path = export.clone();
    let executable = env!("CARGO_BIN_EXE_coglet");
    let socket = root.join("operator.sock");
    let output = tokio::task::spawn_blocking(move || {
        Command::new(python)
            .arg(script)
            .arg("--export")
            .arg(path)
            .arg("--cli")
            .arg(executable)
            .arg("--socket")
            .arg(socket)
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(
        output.status.success(),
        "Python browser failed: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    println!("{}", String::from_utf8_lossy(&output.stdout));
    assert_eq!(
        count(),
        before + 1,
        "only the single explicit Read log tail creates a receipt"
    );
    kernel
        .presence_revoke_grant(observer, None, "presence.get".into())
        .await
        .unwrap();
    assert!(kernel.console_metadata(settings).await.unwrap()["presence"].is_null());
    kernel
        .retire_observation_policy(unsafe { libc::geteuid() })
        .await
        .unwrap();
    let denied = cli(vec![
        "attach".into(),
        "tail".into(),
        "--operator-socket".into(),
        root.join("operator.sock").to_str().unwrap().into(),
        "--operation-id".into(),
        "ed".repeat(16),
        "--device".into(),
        device_key.public().to_string(),
        "--target".into(),
        target.into(),
    ])
    .await;
    assert!(
        !denied.status.success(),
        "revoked observation must not disclose log bytes"
    );
    publisher.abort();
    let _ = publisher.await;
    task.abort();
    let _ = task.await;
    endpoint.close().await;
    kernel
        .transport_disconnected(device_key.public(), token)
        .await
        .unwrap();
}
