//! Actual encrypted Session -> DeviceHandler -> Authority -> runtime WAL.
//! Installed lifecycle state is seeded locally: this does NOT qualify install,
//! patch activation, native execution or daemon-process crash recovery.
use super::*;
use crate::{Snapshot, cbor};
use coglet_proto::{
    signing,
    transport::{ALPN, Role, Session},
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use std::time::Duration;

struct Enrollment;
impl OperationHandler for Enrollment {
    fn handle<'a>(
        &'a self,
        ctx: RequestContext,
        req: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            assert_eq!(req["method"], "hub.enroll");
            json!({"type":"reply","correlation_id":req["correlation_id"],"result":{"selection":{"version":"2.0"},"device":ctx.peer.to_string(),"hub":ctx.local.to_string()}})
        })
    }
}
fn request(target: &str, actor: &str, method: &str, id: u64, params: Value) -> Value {
    let mut req = json!({"method":method,"target":target,"correlation_id":format!("{id:032x}"),"params":params,"timeout_ms":10000});
    if method == "manage.write" {
        req["params"]["actor"] = json!(actor);
    } else {
        req["context"] = json!({"actor":actor});
    }
    req
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn production_manage_control_current_hash_scope_and_wal_reopen() {
    let root = tempfile::tempdir().unwrap();
    let hub_key = SecretKey::from_bytes(&[61; 32]);
    let device_key = SecretKey::from_bytes(&[62; 32]);
    let coglet_key = SecretKey::from_bytes(&[63; 32]);
    let coglet = format!("coglet:{}", coglet_key.public());
    let actor = format!("hub:{}", hub_key.public());
    let foreign = format!("hub:{}", SecretKey::from_bytes(&[64; 32]).public());
    let hub = Endpoint::builder(presets::Minimal)
        .secret_key(hub_key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let device = Endpoint::builder(presets::Minimal)
        .secret_key(device_key)
        .bind()
        .await
        .unwrap();
    let listener = hub.clone();
    let accepted = tokio::spawn(async move { listener.accept().await.unwrap().await.unwrap() });
    let connection = device.connect(hub.addr(), ALPN).await.unwrap();
    let hub_session = Session::with_clock(
        accepted.await.unwrap(),
        hub.id(),
        Role::Hub,
        Arc::new(|| Some(10)),
    )
    .unwrap();
    let device_session =
        Session::with_clock(connection, device.id(), Role::Device, Arc::new(|| Some(10))).unwrap();
    let authority = Authority::open(root.path().join("authority.db")).unwrap();
    authority.open_window(Duration::from_secs(30)).unwrap();
    let methods = ["hub.receipt", "manage.pause", "manage.read", "manage.write"];
    let grants: Vec<_> = methods
        .iter()
        .map(|m| Grant {
            method: (*m).into(),
            target: Some(coglet.clone()),
            expires: 1000,
            generation: 7,
        })
        .collect();
    let invite = authority
        .issue_invite(hub.id(), Duration::from_secs(30), grants.clone())
        .unwrap();
    authority.enroll(hub.id(), Some(&invite)).unwrap();
    for owner in [&actor, &foreign] {
        for grant in &grants {
            authority
                .provision_scope(
                    hub.id(),
                    &Scope {
                        actor: owner.clone(),
                        ticket: None,
                    },
                    grant,
                )
                .unwrap();
        }
    }
    let statement = json!({"purpose":"delegation","hub":hub.id().to_string(),"device":device.id().to_string(),"coglet":coglet,"generation":9,"expires":1000,"methods":methods});
    let proof = json!({"statement":statement,"signer":coglet_key.public().to_string(),"signature":hex::encode(coglet_key.sign(&signing::preimage("delegation",&statement).unwrap()).to_bytes())});
    authority
        .accept_delegation(hub.id(), device.id(), &coglet, &proof, || Some(10))
        .unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["manifest"]["id"] = json!(coglet);
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|p, _| !p.starts_with("/data/"));
    let wal_root = root.path().join("wal");

    let config = DeviceConfig {
        hub: hub.id(),
        device: device.id(),
        wal_root: wal_root.clone(),
        quarantine: root.path().join("quarantine"),
        catalog: json!([]),
        grants: json!({"coglet":coglet,"operations":[],"resources":[]}),
        kill_switch: None,
        targets: BTreeMap::from([(
            coglet.clone(),
            TargetPin {
                fetch_snapshots: BTreeMap::new(),
                manage: ManageLimits {
                    read_paths: vec!["/data/notes/".into()],
                    write_paths: vec!["/data/notes/".into()],
                },
                grant_generation: 7,
                delegation_generation: 9,
                native_schedule: None,
            },
        )]),
        adapter: None,
        profile: None,
    };
    let handler = DeviceHandler::new(
        config.clone(),
        authority.clone(),
        root.path().join("no-git-validator"),
        Arc::new(|| Some(10)),
    )
    .unwrap();
    let wal = handler.wal(&coglet);
    create_private_dir(wal.parent().unwrap()).unwrap();
    let initial_hash = {
        let mut service = RuntimeService::open(&wal, &setup, QUEUE).unwrap();
        service
            .managed_install(
                &json!({"live_commit":"a".repeat(40),"delegation":proof}),
                &"f".repeat(32),
            )
            .unwrap();
        service
            .receiver_read("/data/notes/missing", 0, 64)
            .unwrap_err();

        let files =
            Snapshot::new(serde_json::from_value(setup["initial_files"].clone()).unwrap()).unwrap();
        files.tree_hash().unwrap()
    };
    let handler = Arc::new(handler);
    let serving_hub = tokio::spawn(hub_session.clone().serve(Arc::new(Enrollment)));
    let serving_device = tokio::spawn(device_session.clone().serve(handler.clone()));
    let enroll = json!({"method":"hub.enroll","target":null,"correlation_id":"01".repeat(16),"params":{"invite":null,"offer":{"versions":["2.0"]}},"timeout_ms":10000});
    assert_eq!(
        device_session.request(enroll).await.unwrap()["result"]["selection"]["version"],
        "2.0"
    );
    let write = request(
        &coglet,
        &actor,
        "manage.write",
        2,
        json!({"path":"/data/notes/note","text":"hello λ","expected_hash":initial_hash}),
    );
    let terminal = hub_session.request(write.clone()).await.unwrap();
    assert_eq!(terminal["result"]["state"], "applied", "{terminal}");
    assert_eq!(hub_session.request(write.clone()).await.unwrap(), terminal);
    let read = request(
        &coglet,
        &actor,
        "manage.read",
        3,
        json!({"path":"/data/notes/note","offset":0,"limit":64}),
    );
    let observed = hub_session.request(read.clone()).await.unwrap();
    assert_eq!(observed["result"]["text"], "hello λ", "{observed}");
    let mut expected: BTreeMap<String, String> =
        serde_json::from_value(setup["initial_files"].clone()).unwrap();
    expected.insert("/data/notes/note".into(), hex::encode("hello λ"));
    assert_eq!(
        observed["result"]["snapshot_hash"],
        coglet_fs::snapshot_tree_hash(&expected).unwrap()
    );
    let frozen = digest(&cbor(&json!(expected)).unwrap());
    assert_ne!(observed["result"]["snapshot_hash"], frozen);
    let bad = request(
        &coglet,
        &actor,
        "manage.write",
        4,
        json!({"path":"/data/notes/note","text":"wrong","expected_hash":frozen}),
    );
    assert_eq!(
        hub_session.request(bad).await.unwrap()["error"]["code"],
        "conflict"
    );
    let outside = request(
        &coglet,
        &actor,
        "manage.write",
        5,
        json!({"path":"/data/outside","text":"no","expected_hash":observed["result"]["snapshot_hash"]}),
    );
    assert_eq!(
        hub_session.request(outside).await.unwrap()["error"]["code"],
        "permission_denied"
    );
    let poll = request(
        &coglet,
        &actor,
        "hub.receipt",
        6,
        json!({"operation_id":write["correlation_id"]}),
    );
    assert_eq!(
        hub_session.request(poll.clone()).await.unwrap()["result"],
        terminal["result"]
    );
    let mut foreign_poll = poll.clone();
    foreign_poll["context"]["actor"] = json!(foreign);
    assert_eq!(
        hub_session.request(foreign_poll).await.unwrap()["error"]["code"],
        "not_found"
    );
    let pause = request(&coglet, &actor, "manage.pause", 7, json!({}));
    assert_eq!(
        hub_session.request(pause).await.unwrap()["result"]["state"],
        "applied"
    );

    // Serving tasks own clones. Join both before retiring WAL ownership.
    serving_device.abort();
    serving_hub.abort();
    let _ = serving_device.await;
    let _ = serving_hub.await;
    drop(handler);
    let store = DurableStore::open(&wal).unwrap();
    assert_eq!(store.state().unwrap()["managed"]["paused"], true);
    drop(store);
    let reopened = RuntimeService::open(&wal, &setup, QUEUE).unwrap();
    assert_eq!(
        reopened.receiver_read("/data/notes/note", 0, 64).unwrap(),
        observed["result"]
    );
    assert_eq!(
        reopened.receiver_receipt_for(write["correlation_id"].as_str().unwrap(), &actor, None),
        Some(("manage.write".into(), terminal["result"].clone()))
    );
    drop(reopened);
    drop(hub_session);
    drop(device_session);
    hub.close().await;
    device.close().await;
}
