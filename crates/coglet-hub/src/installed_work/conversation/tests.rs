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
fn reply_reads_are_bounded_to_the_mapped_source_and_request() {
    let receipt = |source: &str, request: u8, n: usize| {
        json!({"source":source,"kind":RECEIPT,
            "payload":{"request_id":id(request),"delivered":true,"message_id":n.to_string()}})
    };
    let mut events = vec![
        receipt("surface:other", 9, 100),
        receipt(&source(), 8, 101),
        json!({"source":source(),"kind":"messaging.chat_message","payload":{"request_id":id(9)}}),
    ];
    events.extend((0..MAX_RECEIPTS + 4).map(|n| receipt(&source(), 9, n)));
    let found = receipts(&[json!({ "events": events })], &source(), &json!(id(9)));
    assert_eq!(found.len(), MAX_RECEIPTS);
    assert_eq!(found[0]["message_id"], (MAX_RECEIPTS + 3).to_string());
    assert!(found.iter().all(|r| r["request_id"] == id(9)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn send_is_recorded_once_kept_while_alive_and_discarded_on_shutdown() {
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
    assert_eq!(replies["result"], json!({"receipts":[]}), "{replies}");
    let map = message(4, "conversation.map", json!({"uid":0}));
    assert!(call(&config, map).await.is_none());

    // Longer than the surface inactivity bound: the session is kept alive.
    tokio::time::sleep(Duration::from_millis(3500)).await;
    assert_eq!(queued(&handler), 1);
    server.shutdown().await;
    assert_eq!(queued(&handler), 0);

    // A restarted host returns the retained receipt and admits nothing again.
    let server = Server::start(config.clone(), handler.clone(), store, &peers)
        .await
        .unwrap();
    assert_eq!(call(&config, send).await.unwrap(), reply);
    assert_eq!(queued(&handler), 0);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn other_uid_is_denied_and_a_wal_commit_reconciles_without_a_second_admission() {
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
        // A newer grant epoch for the source discards what was queued.
        let newer = owner.open().unwrap();
        assert_eq!(queued(&handler), 0);

        // So does the expiry of the grant that admitted it.
        drop(newer);
        owner.session = None;
        owner.grant_us = 2_000_000;
        let bytes = message(2, "conversation.send", chat_send("bye"));
        let request = Request::parse_conversation(&bytes).unwrap();
        let reply = owner.handle(peer(service_uid()), &request);
        assert_eq!(reply["receipt"]["state"], "applied", "{reply}");
        assert_eq!(queued(&handler), 1);
        std::thread::sleep(Duration::from_millis(2100));
        // The runtime applies expiry when a step is next offered, before it
        // builds the batch. This context is too small to run one.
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
