use super::*;
use coglet_proto::authority::Authority;
use coglet_runtime::{
    DeviceConfig, DurableStore, ManageLimits, RuntimeService, TrustedExtensionCatalogPin,
};
use iroh::SecretKey;
use std::{collections::BTreeMap, os::unix::fs::PermissionsExt, path::Path};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const ACTOR: &str = "babybear";
fn key(n: u8) -> SecretKey {
    SecretKey::from_bytes(&[n; 32])
}
fn owner_id() -> String {
    format!("coglet:{}", key(61).public())
}
fn source() -> String {
    format!("surface:{}", key(62).public())
}
fn id(n: u8) -> String {
    format!("{n:02x}").repeat(16)
}

/// A real signed install of the dedicated owner, and the device handler over it.
fn handler(root: &Path) -> DeviceHandler {
    let (hub, target, device) = (key(60), key(61), key(63));
    let owner = owner_id();
    let cases: Value =
        serde_json::from_str(include_str!("../../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["manifest"]["id"] = json!(owner);
    setup["manifest"]["subscriptions"] = json!(["messaging.chat_send"]);
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|p, _| p.starts_with("/code/"));
    let wal = root
        .join("wal")
        .join(coglet_runtime::digest(owner.as_bytes()))
        .join("state.wal");
    std::fs::create_dir_all(wal.parent().unwrap()).unwrap();
    // A receiver install puts the catalog pin and the install identity in the
    // first WAL frame. Only the runtime can write that frame directly, so build
    // the installed state aside and commit it as the first one.
    let scratch = root.join("scratch.wal");
    let catalog = coglet_runtime::TrustedExtensionCatalog::from_pinned_bytes(
        CATALOG.as_bytes(),
        CATALOG_SHA256.trim(),
    )
    .unwrap();
    let mut service = RuntimeService::open_with_catalog(&scratch, &setup, 128, catalog).unwrap();
    let files: BTreeMap<String, String> = setup["initial_files"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(p, b)| {
            let path = p.strip_prefix("/code/").unwrap();
            (path.into(), b.as_str().unwrap().into())
        })
        .collect();
    let revision = coglet_proto::manage_patch::code_tree_hash(&files).unwrap();
    let entries: Vec<Value> = files
        .iter()
        .map(|(p, b)| json!({"path":p,"bytes":b}))
        .collect();
    let mut patch =
        json!({"revision":revision,"generation":1,"files":entries,"signature":"0".repeat(128)});
    let preimage = coglet_proto::manage_patch::Patch::from_value(patch.clone())
        .unwrap()
        .preimage(&hub.public().to_string(), &owner)
        .unwrap();
    patch["signature"] = json!(hex::encode(hub.sign(&preimage).to_bytes()));
    let statement = json!({"purpose":"delegation","hub":hub.public().to_string(),
        "device":device.public().to_string(),"coglet":owner,"generation":1,"expires":1000,
        "methods":["manage.read"]});
    let signature =
        target.sign(&coglet_proto::signing::preimage("delegation", &statement).unwrap());
    let proof = json!({"statement":statement,"signer":target.public().to_string(),
        "signature":hex::encode(signature.to_bytes())});
    service
        .managed_install(
            &json!({"initial":revision,"live_commit":revision,"router":hub.public().to_string(),
                "target":owner,"patch":patch,"delegation":proof}),
            &id(200),
        )
        .unwrap();
    service.managed_start().unwrap();
    drop(service);
    let installed = DurableStore::open(&scratch).unwrap();
    DurableStore::open(&wal)
        .unwrap()
        .commit(installed.state().unwrap(), None)
        .unwrap();
    open_handler(root)
}

/// The device handler over an already installed root, as a new process has it.
fn open_handler(root: &Path) -> DeviceHandler {
    let (hub, device) = (key(60), key(63));
    let owner = owner_id();
    let pin = TargetPin {
        contract_profile: Default::default(),
        gateway_origin: None,
        trusted_extension_catalog: Some(TrustedExtensionCatalogPin {
            json: CATALOG.into(),
            sha256: CATALOG_SHA256.trim().into(),
            additional: Vec::new(),
        }),
        trusted_extension_catalogs: None,
        trace_archive: None,
        manage: ManageLimits::default(),
        grant_generation: 0,
        delegation_generation: 1,
        native_schedule: None,
    };
    DeviceHandler::new(
        DeviceConfig {
            hub: hub.public(),
            device: device.public(),
            wal_root: root.join("wal"),
            quarantine: root.join("quarantine"),
            catalog: json!([]),
            grants: json!({"coglet":owner,"operations":[],"resources":[]}),
            kill_switch: None,
            targets: BTreeMap::from([(owner, pin)]),
            adapter: None,
            profile: None,
        },
        Authority::open(root.join("authority.db")).unwrap(),
        root.join("no-validator"),
        Arc::new(|| Some(1)),
    )
    .unwrap()
}

fn config(root: &Path) -> Config {
    let socket_dir = root.join("conversation");
    std::fs::create_dir(&socket_dir).unwrap();
    std::fs::set_permissions(&socket_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    Config {
        socket_dir,
        uid: service_uid(),
        owner: owner_id(),
        source: source(),
        actor: ACTOR.into(),
    }
}

fn message(n: u8, op: &str, params: Value) -> Vec<u8> {
    serde_json::to_vec(
        &json!({"version":"local-3","operation_id":id(n),"op":op,"timeout_ms":1000,"params":params}),
    )
    .unwrap()
}
fn chat_send(text: &str) -> Value {
    json!({"kind":"messaging.chat_send","payload":{"network":"phone","conversation_id":"c1",
        "request_id":id(9),"text":text}})
}

fn chat_send_as(request: u8, text: &str) -> Value {
    let mut params = chat_send(text);
    params["payload"]["request_id"] = json!(id(request));
    params
}

async fn call(config: &Config, bytes: Vec<u8>) -> Option<Value> {
    let path = config.socket_dir.join("conversation.sock");
    let mut stream = tokio::net::UnixStream::connect(path).await.unwrap();
    stream.write_u32(bytes.len() as u32).await.unwrap();
    stream.write_all(&bytes).await.unwrap();
    let length = stream.read_u32().await.ok()?;
    let mut reply = vec![0; length as usize];
    stream.read_exact(&mut reply).await.unwrap();
    Some(serde_json::from_slice(&reply).unwrap())
}

fn queued(handler: &DeviceHandler) -> usize {
    handler
        .share_service(&owner_id())
        .unwrap()
        .lock()
        .unwrap()
        .queued()
}

#[test]
fn local_3_is_closed_and_the_daemon_parser_refuses_it() {
    let good = message(1, "conversation.send", chat_send("hi"));
    assert!(Request::parse_conversation(&good).is_ok());
    assert!(Request::parse(&good).is_err());
    for (op, params) in [
        ("conversation.map", json!({"uid":1})),
        ("device.list", json!({})),
        (
            "conversation.send",
            json!({"kind":"messaging.chat_receipt","payload":{}}),
        ),
        (
            "conversation.send",
            json!({"kind":"messaging.chat_send","payload":{},"source":source()}),
        ),
        ("conversation.reply.get", json!({"request_id":"x"})),
        (
            "conversation.reply.get",
            json!({"request_id":id(9),"owner":owner_id()}),
        ),
    ] {
        assert!(
            Request::parse_conversation(&message(1, op, params)).is_err(),
            "{op}"
        );
    }
}

#[test]
fn mapping_is_closed_dedicated_and_for_the_service_uid_only() {
    let value = json!({"socket_dir":"/run/c","uid":service_uid(),"owner":owner_id(),
        "source":source(),"actor":ACTOR});
    let parse = |v: &Value| serde_json::from_value::<Config>(v.clone());
    assert!(parse(&value).unwrap().check(&[]).is_ok());
    for (field, bad) in [
        ("uid", json!(service_uid().wrapping_add(1))),
        ("socket_dir", json!("relative")),
        ("actor", json!("")),
        ("source", json!("bad")),
        ("owner", json!("bad")),
    ] {
        let mut changed = value.clone();
        changed[field] = bad;
        assert!(parse(&changed).unwrap().check(&[]).is_err(), "{field}");
    }
    for work in [
        TargetSettings {
            target: owner_id(),
            source: format!("surface:{}", key(70).public()),
            ask: None,
        },
        TargetSettings {
            target: format!("coglet:{}", key(70).public()),
            source: source(),
            ask: None,
        },
    ] {
        assert!(parse(&value).unwrap().check(&[work]).is_err());
    }
    let mut extra = value.clone();
    extra["admin"] = json!(true);
    assert!(parse(&extra).is_err());
}

#[test]
fn only_a_closed_reply_for_the_same_conversation_is_disclosed() {
    let sent = chat_send("hi")["payload"].clone();
    let good = json!({"network":"phone","conversation_id":"c1","message_id":"m1",
        "sender_id":"bot","text":"yo","received_ms":1});
    let read = |v: &Value| reply_message(&serde_json::to_vec(v).unwrap(), &sent);
    assert!(read(&good).is_some());
    for (field, bad) in [
        ("network", json!("slack")),
        ("conversation_id", json!("c2")),
        ("message_id", json!("")),
        ("sender_id", json!("s".repeat(257))),
        ("text", json!("t".repeat(16_385))),
        ("extra", json!(1)),
    ] {
        let mut changed = good.clone();
        changed[field] = bad;
        assert!(read(&changed).is_none(), "{field}");
    }
    let mut padded = serde_json::to_vec(&good).unwrap();
    padded.resize(MAX_REPLY_FILE + 1, b' ');
    assert!(reply_message(&padded, &sent).is_none());
}

/// One committed step of the owner that writes `files`.
fn step(owner: &Owner, files: Value) {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../../conformance/abi/cases.json")).unwrap();
    let case = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    let mut context = case["inputs"].clone();
    context["budgets"] = case["manifest"]["budgets"].clone();
    context["boundary"] = json!([]);
    context["logical_time"] = json!(owner.now().unwrap());
    let mut script = case["guest_script"].clone();
    script["writes"] = files;
    owner
        .runtime
        .lock()
        .unwrap()
        .run_next(&context, &mut coglet_runtime::MockEngine::new(script))
        .unwrap()
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn send_is_recorded_once_and_stays_queued_across_shutdown() {
    // A short root: a Unix socket path is limited to about 100 bytes.
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let handler = handler(dir.path());
    let database = dir.path().join("kernel.db");
    let store = Arc::new(Mutex::new(Store::open(&database).unwrap()));
    let config = config(dir.path());
    let peers = BTreeSet::new();
    let server = Server::start(config.clone(), handler.clone(), store.clone(), &peers)
        .await
        .unwrap();

    let send = message(1, "conversation.send", chat_send("hi"));
    let reply = call(&config, send.clone()).await.unwrap();
    assert_eq!(reply["receipt"]["state"], "applied", "{reply}");
    assert_eq!(reply["result"], Value::Null);
    assert_eq!(queued(&handler), 1);
    assert_eq!(call(&config, send.clone()).await.unwrap(), reply);
    let changed = message(1, "conversation.send", chat_send("other"));
    let conflict = call(&config, changed).await.unwrap();
    assert_eq!(conflict["error"]["code"], "conflict", "{conflict}");
    let invalid = message(
        2,
        "conversation.send",
        json!({"kind":"messaging.chat_send","payload":{}}),
    );
    let refused = call(&config, invalid).await.unwrap();
    assert_eq!(refused["receipt"]["state"], "failed", "{refused}");
    assert_eq!(queued(&handler), 1);

    let read = message(3, "conversation.reply.get", json!({"request_id":id(9)}));
    let replies = call(&config, read).await.unwrap();
    assert_eq!(
        replies["result"],
        json!({"receipts":[],"messages":[]}),
        "{replies}"
    );
    let map = message(4, "conversation.map", json!({"uid":0}));
    assert!(call(&config, map).await.is_none());

    // Longer than the surface inactivity bound: the session is kept alive.
    tokio::time::sleep(Duration::from_millis(3500)).await;
    assert_eq!(queued(&handler), 1);
    server.shutdown().await;
    assert_eq!(queued(&handler), 1);

    // A restarted host returns the retained receipt and admits nothing again.
    let server = Server::start(config.clone(), handler.clone(), store, &peers)
        .await
        .unwrap();
    assert_eq!(call(&config, send).await.unwrap(), reply);
    assert_eq!(queued(&handler), 1);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn other_uid_is_denied_and_queued_sends_last_only_as_long_as_their_grant() {
    let dir = tempfile::tempdir().unwrap();
    let handler = handler(dir.path());
    let database = dir.path().join("kernel.db");
    let store = Arc::new(Mutex::new(Store::open(&database).unwrap()));
    let config = config(dir.path());
    handler
        .provision_private_owner(
            &config.owner,
            &config.source,
            vec![EVENTS[0].into(), RECEIPT.into(), EVENTS[1].into()],
            BTreeSet::from([ACTOR.into()]),
        )
        .await
        .unwrap();
    let runtime = handler.share_service(&config.owner).unwrap();
    tokio::task::spawn_blocking(move || {
        let mut owner = Owner {
            handler: handler.clone(),
            runtime,
            store,
            config,
            session: None,
            beaten: Instant::now(),
            grant_us: GRANT_US,
        };
        let bytes = message(1, "conversation.send", chat_send("hi"));
        let request = Request::parse_conversation(&bytes).unwrap();
        let peer = |uid| PeerIdentity {
            uid,
            gid: None,
            pid: None,
        };
        let denied = owner.handle(peer(service_uid().wrapping_add(1)), &request);
        assert_eq!(denied["error"]["code"], "permission_denied", "{denied}");
        assert_eq!(queued(&handler), 0);
        // The crash window: the WAL has the event, the operator receipt does not.
        owner.admit(service_uid(), request.value()).unwrap();
        let reply = owner.handle(peer(service_uid()), &request);
        assert_eq!(reply["receipt"]["state"], "applied", "{reply}");
        assert_eq!(queued(&handler), 1);
        // A replaced session resumes the same grant epoch and keeps the queue.
        let epoch = owner.session.as_ref().unwrap().grant_epoch();
        owner.session.take().unwrap().disconnect();
        owner.beat().unwrap();
        assert_eq!(owner.session.as_ref().unwrap().grant_epoch(), epoch);
        assert_eq!(queued(&handler), 1);

        // The committed step produces the receipt and discloses its reply.
        let read = message(5, "conversation.reply.get", json!({"request_id":id(9)}));
        let read = Request::parse_conversation(&read).unwrap();
        let answer = json!({"network":"phone","conversation_id":"c1","message_id":"m1",
            "sender_id":"bot","text":"yo","received_ms":1});
        let path = format!("{REPLIES}/{}.json", id(9));
        step(
            &owner,
            json!({ path: hex::encode(serde_json::to_vec(&answer).unwrap()) }),
        );
        assert_eq!(queued(&handler), 0);
        let found = owner.handle(peer(service_uid()), &read);
        assert_eq!(
            found["result"],
            json!({"receipts":[{"request_id":id(9),"delivered":true,"message_id":"m1"}],
                "messages":[answer]}),
            "{found}"
        );

        // A newer grant epoch for the source still discards what was queued.
        let bytes = message(2, "conversation.send", chat_send_as(8, "again"));
        let request = Request::parse_conversation(&bytes).unwrap();
        owner.handle(peer(service_uid()), &request);
        assert_eq!(queued(&handler), 1);
        let mut newer = SurfaceSession::with_service(
            SurfaceBinding::new(owner.config.source.clone(), vec![owner.config.owner.clone()])
                .unwrap(),
            owner.runtime.clone(),
        )
        .unwrap();
        let now = owner.now().unwrap();
        let next = newer.grant_epoch() + 1;
        for frame in [
            json!({"type":"hello","body":{"surface":source(),"offer":{"versions":["0.2","0.1"]},"clock":now,"correlation_id":id(1)}}),
            json!({"type":"capabilities","body":{"revision":1,"clock":now,"entries":[],"correlation_id":id(2)}}),
            json!({"type":"grants","body":{"epoch":next,"entries":[],"correlation_id":id(3)}}),
        ] {
            super::super::send(&mut newer, now, frame).unwrap();
        }
        assert_eq!(queued(&handler), 0);
        let gone = message(6, "conversation.reply.get", json!({"request_id":id(8)}));
        let gone = Request::parse_conversation(&gone).unwrap();
        let found = owner.handle(peer(service_uid()), &gone);
        assert_eq!(
            found["result"],
            json!({"receipts":[{"request_id":id(8),"delivered":false}],"messages":[]}),
            "{found}"
        );

        // So does the expiry of the grant that admitted it.
        drop(newer);
        owner.session = None;
        owner.grant_us = 2_000_000;
        let bytes = message(3, "conversation.send", chat_send_as(7, "bye"));
        let request = Request::parse_conversation(&bytes).unwrap();
        let reply = owner.handle(peer(service_uid()), &request);
        assert_eq!(reply["receipt"]["state"], "applied", "{reply}");
        assert_eq!(queued(&handler), 1);
        std::thread::sleep(Duration::from_millis(2100));
        // Resuming never extends it. The runtime applies expiry when a step is
        // next offered, before it builds the batch; this context runs none.
        owner.session = None;
        let now = owner.now().unwrap();
        let step = owner.runtime.lock().unwrap().run_next(
            &json!({ "logical_time": now }),
            &mut coglet_runtime::MockEngine::new(json!([])),
        );
        assert!(step.is_err());
        assert_eq!(queued(&handler), 0);
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_queued_send_survives_a_runtime_reopen() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let first = handler(dir.path());
    let database = dir.path().join("kernel.db");
    let store = Arc::new(Mutex::new(Store::open(&database).unwrap()));
    let config = config(dir.path());
    let peers = BTreeSet::new();
    let server = Server::start(config.clone(), first.clone(), store.clone(), &peers)
        .await
        .unwrap();
    let send = message(1, "conversation.send", chat_send("hi"));
    let reply = call(&config, send).await.unwrap();
    assert_eq!(reply["receipt"]["state"], "applied", "{reply}");
    // A request_id names one send: its reply file cannot answer another.
    let again = message(3, "conversation.send", chat_send("again"));
    let refused = call(&config, again).await.unwrap();
    assert_eq!(
        refused["receipt"]["error"]["code"], "permission_denied",
        "{refused}"
    );
    assert_eq!(queued(&first), 1);
    server.shutdown().await;
    drop(first);

    let second = open_handler(dir.path());
    let server = Server::start(config.clone(), second.clone(), store, &peers)
        .await
        .unwrap();
    assert_eq!(queued(&second), 1);
    let read = message(2, "conversation.reply.get", json!({"request_id":id(9)}));
    let found = call(&config, read).await.unwrap();
    assert_eq!(
        found["result"],
        json!({"receipts":[],"messages":[]}),
        "{found}"
    );
    server.shutdown().await;

    // Recovery with the same mapping keeps the queue; without it, it discards.
    second
        .recover_running_retaining(Some(config.retained()))
        .await
        .unwrap();
    assert_eq!(queued(&second), 1);
    // The actor is part of the mapping.
    let (owner, source, actor) = config.retained();
    second
        .recover_running_retaining(Some((owner, source, format!("{actor}-other"))))
        .await
        .unwrap();
    assert_eq!(queued(&second), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn conversation_serves_after_work_ends_until_the_host_stops() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let handler = handler(dir.path());
    let database = dir.path().join("kernel.db");
    let store = Arc::new(Mutex::new(Store::open(&database).unwrap()));
    let config = config(dir.path());
    let server = Server::start(config.clone(), handler, store, &BTreeSet::new())
        .await
        .unwrap();
    let (stop, mut stopped) = oneshot::channel();
    let retained = tokio::spawn(async move {
        server
            .outlive_work(Some("Work original peer ended"), &mut stopped)
            .await;
    });
    let send = message(1, "conversation.send", chat_send("hi"));
    let reply = call(&config, send).await.unwrap();
    assert_eq!(reply["receipt"]["state"], "applied", "{reply}");
    assert!(!retained.is_finished());
    stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), retained)
        .await
        .unwrap()
        .unwrap();
}
