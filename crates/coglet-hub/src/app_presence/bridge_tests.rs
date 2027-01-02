use super::{super::accounts::tests::signed_in, *};
use iroh::SecretKey;

async fn say(stream: &mut UnixStream, value: Value) -> Value {
    socket::write(stream, &value).await.unwrap();
    let answer = tokio::time::timeout(Duration::from_secs(5), socket::read(stream));
    answer.await.unwrap().unwrap()
}

/// Being signed in is not enough: the switch on the Mac decides, at each read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_is_read_only_while_the_app_offers_it() {
    let root = tempfile::tempdir().unwrap();
    let device = SecretKey::generate().public();
    let clock = super::super::clock::resume(root.path()).unwrap();
    let kernel = crate::Kernel::open_with_presence_clock(
        root.path(),
        device,
        Arc::new(|| Some(1)),
        clock.clone(),
    )
    .unwrap();
    let face = format!("coglet:{}", SecretKey::generate().public());
    let backend = AppPresenceBackend::new(kernel, &face, clock).unwrap();
    let (accounts, asked) = signed_in(json!({"status":200,"data":[]}));
    let mut bridge = Bridge::new(Arc::new(backend), Arc::new(accounts));
    // A credential broker that hangs. Its timeout makes a blocking catalog fail, not hang.
    let (release, held) = std::sync::mpsc::channel::<()>();
    let held = Mutex::new(held);
    Arc::get_mut(&mut bridge).unwrap().media =
        super::super::media::Media::new(Arc::new(move |_| {
            let _ = held.lock().unwrap().recv_timeout(Duration::from_secs(30));
            Err("no credential".into())
        }));
    let tool = "github.notifications";
    let read = |in_time| {
        let bridge = bridge.clone();
        let read = move || bridge.read_account(tool, &json!({}), in_time);
        async move { tokio::task::spawn_blocking(read).await.unwrap() }
    };
    let offer = |tools: &[&str]| {
        let catalog = tools.iter().map(|name| json!({"name": name})).collect();
        let peer = Peer {
            pid: None,
            generation: 1,
            planner: false,
            place: None,
            sender: mpsc::channel(1).0,
            catalog,
            docs: Vec::new(),
            skills: Vec::new(),
            pending: Mutex::default(),
        };
        let mut peers = bridge.peers.lock().unwrap();
        peers.insert("computer".into(), Arc::new(peer));
    };

    assert_eq!(read(true).await["error"], "switched_off");
    assert_eq!(
        bridge.make_image("media.generate_image", &json!({"prompt":"x"}), || true)["error"],
        "switched_off"
    );
    offer(&["media.generate_image"]);
    assert_eq!(
        bridge.make_image("media.generate_image", &json!({"prompt":"x"}), || false)["error"],
        "cancelled"
    );
    // Ordinary conversation handling reads the catalog while the broker still hangs.
    offer(&["display.list", "media.generate_image"]);
    let since = std::time::Instant::now();
    for _ in 0..100 {
        assert_eq!(bridge.catalog().unwrap(), [json!({"name": "display.list"})]);
        // Domain-aware planner reads must preserve the same nonblocking media gate.
        assert_eq!(
            bridge.domain_catalog("computer").unwrap(),
            [json!({"name": "display.list"})]
        );
        assert!(!bridge.offers_browser());
    }
    assert!(since.elapsed() < Duration::from_secs(5));
    drop(release);
    offer(&[]);
    // Settings can ask about the account. That offers nothing.
    let (mut settings, hub) = UnixStream::pair().unwrap();
    let asking = bridge.clone();
    tokio::spawn(async move { asking.connection(hub).await });
    let question = json!({"kind":"account","service":"github","do":"status"});
    assert_eq!(say(&mut settings, question).await["state"], "connected");
    assert_eq!(read(true).await["error"], "switched_off");
    offer(&["display.list", "slack.search"]);
    assert_eq!(read(true).await["error"], "switched_off");
    assert!(!asked.try_iter().any(|(path, _)| path.contains("/tools/")));

    offer(&["display.list", tool]);
    assert_eq!(read(false).await["error"], "deadline_exceeded");
    assert_eq!(read(true).await["unread"], json!([]));
    offer(&["display.list"]);
    assert_eq!(read(true).await["error"], "switched_off");
}

fn resource() -> Value {
    json!({"id":"getting-started","name":"Getting started","summary":"A reference recipe",
        "triggers":["start"],"version":"1","sha256":"a".repeat(64)})
}
fn registration() -> Value {
    json!({"kind":"register","domain":"minecraft","device":SecretKey::generate().public().to_string(),
        "match_rules":[{"app_bundle_id":"net.minecraft"}],
        "catalog":[{"name":"world.inspect","parameters":{"type":"object"}}],
        "docs":[resource()],"skills":[resource()]})
}
fn check(raw: Value) -> Result<Vec<Value>, String> {
    let mut r: Register = serde_json::from_value(raw).map_err(|_| "invalid registration")?;
    validate_and_filter_catalog(&r.domain, &mut r.catalog, r.planner)?;
    validate_resources(&r.docs)?;
    validate_resources(&r.skills)?;
    Ok(r.catalog)
}
#[test]
fn manifests_are_bounded_and_computer_stays_allowlisted() {
    assert!(check(registration()).is_ok());
    for field in ["docs", "skills"] {
        for bad in [
            json!([{"id":"x","name":"x","summary":"x","body":"not inline"}]),
            json!(vec![resource(); 65]),
            json!([resource(), resource()]),
        ] {
            let mut r = registration();
            r[field] = bad;
            assert!(check(r).is_err());
        }
        for (key, bad) in [
            ("id", json!("../escape")),
            ("name", json!("x".repeat(129))),
            ("summary", json!("x".repeat(513))),
            ("triggers", json!(vec!["x"; 17])),
            ("triggers", json!(["x".repeat(129)])),
            ("version", json!("x".repeat(65))),
            ("sha256", json!("not-a-hash")),
        ] {
            let mut r = registration();
            r[field][0][key] = bad;
            assert!(check(r).is_err(), "{field}.{key}");
        }
        let mut r = registration();
        let mut entries = Vec::new();
        for n in 0..64 {
            let mut entry = resource();
            entry["id"] = json!(format!("id-{n}"));
            entry["summary"] = json!("s".repeat(512));
            entry["triggers"] = json!(vec!["t".repeat(128); 16]);
            entries.push(entry);
        }
        r[field] = json!(entries);
        assert!(check(r).is_err());
    }
    for name in [
        "World.inspect",
        "world..inspect",
        "inspect",
        "docs.read",
        "skills.read",
    ] {
        let mut r = registration();
        r["catalog"][0]["name"] = json!(name);
        assert!(check(r).is_err());
    }
    let mut duplicated = registration();
    duplicated["catalog"] = json!([duplicated["catalog"][0], duplicated["catalog"][0]]);
    assert!(check(duplicated).is_err());
    let mut r = registration();
    r["catalog"][0]["parameters"]["type"] = json!("array");
    assert!(check(r).is_err());
    let mut r = registration();
    r["catalog"] = json!(vec![r["catalog"][0].clone(); 65]);
    assert!(check(r).is_err());
    let mut r = registration();
    r["catalog"][0]["description"] = json!("x".repeat(65_536));
    assert!(check(r).is_err());
    let mut r = registration();
    r["domain"] = json!("computer");
    // Unknown capabilities on `computer` are filtered out for mixed-version rollout safety.
    assert!(check(r.clone()).unwrap().is_empty());
    let mut full: Vec<Value> = coglet_llm::computer::CAPABILITIES
        .iter()
        .chain([super::super::chrome::PRESS].iter())
        .map(|name| json!({"name":name,"parameters":{"type":"object"}}))
        .collect();
    r["catalog"] = json!(full.clone());
    assert_eq!(check(r.clone()).unwrap().len(), full.len());
    // Pre-filter catalog exceeding CAPABILITIES.len() + 1 with unknown future tools still succeeds.
    for i in 0..20 {
        full.push(json!({"name":format!("future.tool_{i}"),"parameters":{"type":"object"}}));
    }
    let mut mixed = r.clone();
    mixed["catalog"] = json!(full);
    assert_eq!(
        check(mixed).unwrap().len(),
        coglet_llm::computer::CAPABILITIES.len() + 1
    );
    // Pre-filter sanity cap (> 256) still rejects oversized catalogs.
    let mut huge = r.clone();
    huge["catalog"] = json!(
        (0..257)
            .map(|i| json!({"name":format!("future.tool_{i}"),"parameters":{"type":"object"}}))
            .collect::<Vec<_>>()
    );
    assert!(check(huge).is_err());
    let mut duplicate = r.clone();
    duplicate["catalog"] = json!([r["catalog"][0], r["catalog"][0]]);
    assert!(check(duplicate).is_err());
    r.as_object_mut().unwrap().remove("catalog");
    r.as_object_mut().unwrap().remove("docs");
    r.as_object_mut().unwrap().remove("skills");
    assert!(check(r).is_ok()); // Legacy registration has no new required fields.
}

#[tokio::test]
async fn bridge_send_cancel_emits_cancel_frame() {
    let root = tempfile::tempdir().unwrap();
    let device = SecretKey::generate().public();
    let clock = super::super::clock::resume(root.path()).unwrap();
    let kernel = crate::Kernel::open_with_presence_clock(
        root.path(),
        device,
        Arc::new(|| Some(1)),
        clock.clone(),
    )
    .unwrap();
    let face = format!("coglet:{}", SecretKey::generate().public());
    let backend = AppPresenceBackend::new(kernel, &face, clock).unwrap();
    use crate::face_presence::PresenceBackend;
    backend.init_or_upsert_face(device).await.unwrap();
    let (accounts, _) = signed_in(json!({"status":200,"data":[]}));
    let bridge = Bridge::new(Arc::new(backend), Arc::new(accounts));
    let (mut adapter, hub) = UnixStream::pair().unwrap();
    let serving = bridge.clone();
    let task = tokio::spawn(async move { serving.connection(hub).await });
    let reg = json!({
        "kind": "register",
        "domain": "computer",
        "device": device.to_string(),
        "match_rules": [],
        "catalog": [
            {"name": "shell.exec", "parameters": {"type": "object"}},
            {"name": "future.unknown_cap", "parameters": {"type": "object"}}
        ]
    });
    assert_eq!(say(&mut adapter, reg).await["kind"], "registered");
    assert_eq!(bridge.catalog().unwrap().len(), 1);
    assert_eq!(bridge.catalog().unwrap()[0]["name"], "shell.exec");
    bridge.send_cancel("computer", "turn-cancel-42").await;
    let frame = socket::read(&mut adapter).await.unwrap();
    assert_eq!(frame["kind"], "cancel");
    assert_eq!(frame["turn_id"], "turn-cancel-42");
    drop(adapter);
    let _ = task.await;
}

#[tokio::test]
async fn domain_indices_and_read_only_resources_round_trip() {
    let root = tempfile::tempdir().unwrap();
    let device = SecretKey::generate().public();
    let clock = super::super::clock::resume(root.path()).unwrap();
    let kernel = crate::Kernel::open_with_presence_clock(
        root.path(),
        device,
        Arc::new(|| Some(1)),
        clock.clone(),
    )
    .unwrap();
    let face = format!("coglet:{}", SecretKey::generate().public());
    let backend = AppPresenceBackend::new(kernel, &face, clock).unwrap();
    use crate::face_presence::PresenceBackend;
    backend.init_or_upsert_face(device).await.unwrap();
    let (accounts, _) = signed_in(json!({"status":200,"data":[]}));
    let bridge = Bridge::new(Arc::new(backend), Arc::new(accounts));
    let (mut adapter, hub) = UnixStream::pair().unwrap();
    let serving = bridge.clone();
    let task = tokio::spawn(async move { serving.connection(hub).await });
    let mut reg = registration();
    reg["device"] = json!(device.to_string());
    assert_eq!(say(&mut adapter, reg.clone()).await["kind"], "registered");
    assert_eq!(
        bridge.domain_catalog("minecraft").unwrap(),
        reg["catalog"].as_array().unwrap().clone()
    );
    assert_eq!(
        serde_json::to_value(bridge.domain_docs("minecraft").unwrap()).unwrap(),
        reg["docs"]
    );
    assert_eq!(
        bridge.domain_docs("minecraft").unwrap(),
        bridge.domain_skills("minecraft").unwrap()
    );
    assert_eq!(bridge.catalog().unwrap_err(), "Computer disconnected");
    assert!(bridge.domain_docs("editor").is_err());
    assert!(bridge.domain_skills("computer").is_err());
    assert!(
        bridge
            .read_resource("minecraft", "docs.write", "getting-started")
            .await
            .is_err()
    );
    assert!(
        bridge
            .read_resource("minecraft", "docs.read", "missing")
            .await
            .is_err()
    );
    // Two simultaneous reads, answered in reverse order on the same framed connection.
    let mut docs = bridge.request("minecraft",json!({"kind":"tool_call","capability":"docs.read","arguments":{"id":"getting-started"}})).await.unwrap();
    let mut skills = bridge.request("minecraft",json!({"kind":"tool_call","capability":"skills.read","arguments":{"id":"getting-started"}})).await.unwrap();
    let d = socket::read(&mut adapter).await.unwrap();
    let k = socket::read(&mut adapter).await.unwrap();
    assert_eq!(d["capability"], "docs.read");
    assert_eq!(k["capability"], "skills.read");
    socket::write(
        &mut adapter,
        &json!({"kind":"tool_result","id":k["id"],"result":{"body":"starter"}}),
    )
    .await
    .unwrap();
    socket::write(
        &mut adapter,
        &json!({"kind":"tool_result","id":d["id"],"result":{"body":"reference"}}),
    )
    .await
    .unwrap();
    assert_eq!(docs.next().await.unwrap()["result"]["body"], "reference");
    assert_eq!(skills.next().await.unwrap()["result"]["body"], "starter");
    drop(docs);
    drop(skills);
    // The public convenience method uses exactly the same multiplexed path.
    let read = bridge.read_resource("minecraft", "docs.read", "getting-started");
    let answer = async {
        let request = socket::read(&mut adapter).await.unwrap();
        socket::write(&mut adapter,&json!({"kind":"tool_result","id":request["id"],"result":{"body":"x".repeat(MAX_RESOURCE_REPLY)}})).await.unwrap();
    };
    let (result, ()) = tokio::join!(read, answer);
    assert!(result.is_err());
    let mut reply = bridge.request("minecraft",json!({"kind":"tool_call","capability":"skills.read","arguments":{"id":"getting-started"}})).await.unwrap();
    let _ = socket::read(&mut adapter).await.unwrap();
    reply.resource_deadline = Some(tokio::time::Instant::now());
    assert_eq!(reply.next().await.unwrap_err(), "domain reply timeout");
    drop(reply);
    assert!(
        bridge
            .peer("minecraft")
            .unwrap()
            .pending
            .lock()
            .unwrap()
            .is_empty()
    );
    drop(adapter);
    assert!(task.await.unwrap().is_err());
    assert!(bridge.domain_catalog("minecraft").is_err());
    assert!(bridge.domain_docs("minecraft").is_err());
}

#[test]
fn a_planner_domain_keeps_to_its_own_names() {
    let tool = |name: &str| json!({"name":name,"parameters":{"type":"object"}});
    let register = |domain: &str, catalog: Vec<Value>| {
        check(
            json!({"kind":"register","domain":domain,"planner":true,"match_rules":[],
            "device":SecretKey::generate().public().to_string(),"catalog":catalog}),
        )
    };
    assert!(register("my-editor", vec![tool("my_editor.open")]).is_ok());
    for domain in [
        "computer",
        "chrome",
        "app",
        "docs",
        "skills",
        "web",
        "web-page",
        "shell",
        "fs",
        "browser",
        "1password",
    ] {
        assert!(register(domain, vec![]).is_err(), "{domain}");
    }
    for name in ["other.open", "my_editor", "my-editor.open"] {
        assert!(register("my-editor", vec![tool(name)]).is_err(), "{name}");
    }
    let longest = format!("my_editor.{}", "a".repeat(54));
    assert!(register("my-editor", vec![tool(&longest)]).is_ok());
    assert!(register("my-editor", vec![tool(&(longest + "a"))]).is_err());
    let untyped = json!({"name":"my_editor.open","parameters":{"type":"string"}});
    assert!(register("my-editor", vec![untyped]).is_err());
    // Without `planner`, a registration is read as before.
    assert!(check(registration()).is_ok());
}
