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

fn open_retired_wal(path: &Path) -> DurableStore {
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        match DurableStore::open(path) {
            Ok(store) => return store,
            Err(error)
                if error
                    == "WAL already owned: lock acquisition failed because the operation would block"
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(10))
            }
            Err(error) => panic!("retired WAL failed to reopen: {error}"),
        }
    }
}

// Cold receiver recovery authenticates the original install, independently of
// the delegated manage methods exercised by these synthetic fixtures.
fn signed_install_identity(hub: &iroh::SecretKey, target: &str, delegation: Value) -> Value {
    let statement = json!({"purpose":"hub-ref","hub":hub.public().to_string(),
        "coglet":target,"ref":"refs/heads/hub","old":null,"new":"a".repeat(40),
        "archive_sha256":"0".repeat(64),"generation":1});
    let signature = hex::encode(
        hub.sign(&signing::preimage("hub-ref", &statement).unwrap())
            .to_bytes(),
    );
    json!({"live_commit":"a".repeat(40),"delegation":delegation,
        "initial":{"signer":hub.public().to_string(),"statement":statement,"signature":signature}})
}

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
    exercise_manage_control(false, "1.0").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn production_manage_alias_original_delegation_canonical_receipt_and_wal_reopen() {
    exercise_manage_control(true, "1.0").await;
}

#[cfg(feature = "native-engine")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn production_manage_read_grants_do_not_disclose_guest_read_paths() {
    exercise_manage_control(false, "1.2").await;
}

// Distinct independent fixtures need distinct authenticated endpoint identities:
// Session's admission registry is keyed by (local, peer), not UDP address/SQL.
// Keep these deterministic identities unchanged within each reopen/reconnect.
fn fixture_keys(scenario: &str) -> (SecretKey, SecretKey) {
    use sha2::{Digest, Sha256};
    let key = |role: &str| {
        SecretKey::from_bytes(
            &Sha256::digest(format!("manage-control-fixture:{scenario}:{role}")).into(),
        )
    };
    (key("hub"), key("device"))
}

#[test]
fn manage_fixtures_have_disjoint_endpoint_identity_pairs() {
    let pairs: std::collections::BTreeSet<_> =
        ["canonical", "aliases", "installed-patch", "private-reads"]
            .map(|scenario| {
                let (hub, device) = fixture_keys(scenario);
                (hub.public(), device.public())
            })
            .into_iter()
            .collect();
    assert_eq!(
        pairs.len(),
        4,
        "independent fixtures must not share process-wide peer admission"
    );
}

async fn exercise_manage_control(aliases: bool, abi: &str) {
    let root = tempfile::tempdir().unwrap();
    let private_reads = abi == "1.2";
    let (hub_key, device_key) = fixture_keys(if private_reads {
        "private-reads"
    } else if aliases {
        "aliases"
    } else {
        "canonical"
    });
    let coglet_key = SecretKey::from_bytes(&[63; 32]);
    let coglet = format!("coglet:{}", coglet_key.public());
    let actor = format!("hub:{}", hub_key.public());
    let foreign = format!("hub:{}", SecretKey::from_bytes(&[64; 32]).public());
    let hub = Endpoint::builder(presets::Minimal)
        // Local encrypted peer tests must not depend on LAN firewall admission.
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
        .secret_key(hub_key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let device = Endpoint::builder(presets::Minimal)
        // Local encrypted peer tests must not depend on LAN firewall admission.
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
        .secret_key(device_key)
        .bind()
        .await
        .unwrap();
    let advertised: Vec<_> = hub.addr().ip_addrs().copied().collect();
    assert!(
        !advertised.is_empty() && advertised.iter().all(|addr| addr.ip().is_loopback()),
        "local manage receiver test must advertise only loopback: {advertised:?}"
    );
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
    let canonical_methods = ["hub.receipt", "manage.pause", "manage.read", "manage.write"];
    let methods = if aliases {
        ["hub.receipt", "debug.pause", "debug.read", "debug.write"]
    } else {
        canonical_methods
    };
    let grants: Vec<_> = canonical_methods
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
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["manifest"]["id"] = json!(coglet);
    if private_reads {
        setup["manifest"]["version"] = json!(abi);
        setup["manifest"]["execution_profile"] = json!(coglet_types::staged_read::PROFILE);
    }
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
                contract_profile: Default::default(),
                trusted_extension_catalog: None,
                trusted_extension_catalogs: None,
                gateway_origin: None,
                trace_archive: None,
                manage: ManageLimits {
                    read_paths: vec!["/data/".into(), "@step/".into()],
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
    // Provision before starting recovery drivers: creating a second WAL owner
    // after handler startup races its legitimate startup inspection.
    let wal = config
        .wal_root
        .join(digest(coglet.as_bytes()))
        .join("state.wal");
    create_private_dir(wal.parent().unwrap()).unwrap();
    let initial_hash = {
        let mut service = RuntimeService::open(&wal, &setup, QUEUE).unwrap();
        service
            .managed_install(
                &signed_install_identity(&hub_key, &coglet, proof),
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
    let handler = Arc::new(
        DeviceHandler::new(
            config.clone(),
            authority.clone(),
            root.path().join("no-git-validator"),
            Arc::new(|| Some(10)),
        )
        .unwrap(),
    );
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
    let mut initial_write = write.clone();
    if aliases {
        initial_write["method"] = json!("debug.write");
    }
    let terminal = hub_session.request(initial_write).await.unwrap();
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
    for (id, path) in [(30, "/data/inbox.jsonl"), (31, "@step/0")] {
        let read = request(
            &coglet,
            &actor,
            "manage.read",
            id,
            json!({"path":path,"offset":0,"limit":64}),
        );
        // ADR-0038 also masks unknown/inaccessible step history in ABI 1.0
        // when the ownership foundation is selected. Keep the featureless
        // not-found control and ABI-1.2 inbox refusal independently intact.
        let private_step =
            cfg!(feature = "private-ownership-foundation") && path.starts_with("@step/");
        let code = if private_reads || private_step {
            "permission_denied"
        } else {
            "not_found"
        };
        assert_eq!(
            hub_session.request(read.clone()).await.unwrap(),
            fail(&read, code)
        );
    }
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
    let store = open_retired_wal(&wal);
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

// This test starts from seeded lifecycle state, not the unconverted install saga.
// The patch itself crosses the production encrypted stream, Authority, and WAL.
fn code_patch(
    key: &SecretKey,
    target: &str,
    base: &str,
    files: &BTreeMap<String, String>,
    generation: u64,
) -> Vec<u8> {
    use coglet_proto::manage_patch::{Patch, code_tree_hash};
    let changes: Vec<_> = files
        .iter()
        .map(|(p, b)| json!({"path":p,"bytes":b}))
        .collect();
    let mut value = json!({"base":base,"revision":code_tree_hash(files).unwrap(),"generation":generation,"files":changes,"signature":"00".repeat(64)});
    let patch = Patch::from_value(value.clone()).unwrap();
    value["signature"] = json!(hex::encode(
        key.sign(&patch.preimage(&key.public().to_string(), target).unwrap())
            .to_bytes()
    ));
    coglet_proto::wire::encode(&value).unwrap()
}
fn patch_request(target: &str, actor: &str, id: u64, bytes: &[u8]) -> Value {
    request(
        target,
        actor,
        "manage.patch",
        id,
        json!({"size":bytes.len(),"sha256":digest(bytes)}),
    )
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn production_installed_patch_cas_private_files_and_interrupted_sql_mirror() {
    let root = tempfile::tempdir().unwrap();
    let (hub_key, device_key) = fixture_keys("installed-patch");
    let coglet_key = SecretKey::from_bytes(&[63; 32]);
    let coglet = format!("coglet:{}", coglet_key.public());
    let actor = format!("hub:{}", hub_key.public());
    let foreign = format!("hub:{}", SecretKey::from_bytes(&[64; 32]).public());
    let hub = Endpoint::builder(presets::Minimal)
        // Local encrypted peer tests must not depend on LAN firewall admission.
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
        .secret_key(hub_key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let device = Endpoint::builder(presets::Minimal)
        // Local encrypted peer tests must not depend on LAN firewall admission.
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
        .secret_key(device_key)
        .bind()
        .await
        .unwrap();
    let advertised: Vec<_> = hub.addr().ip_addrs().copied().collect();
    assert!(
        !advertised.is_empty() && advertised.iter().all(|addr| addr.ip().is_loopback()),
        "local manage receiver test must advertise only loopback: {advertised:?}"
    );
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
    let methods = ["hub.receipt", "manage.patch", "manage.read", "manage.write"];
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
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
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
                contract_profile: Default::default(),
                trusted_extension_catalog: None,
                trusted_extension_catalogs: None,
                gateway_origin: None,
                trace_archive: None,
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
    // Provision before starting recovery drivers: creating a second WAL owner
    // after handler startup races its legitimate startup inspection.
    let wal = config
        .wal_root
        .join(digest(coglet.as_bytes()))
        .join("state.wal");
    create_private_dir(wal.parent().unwrap()).unwrap();
    let _initial_hash = {
        let mut service = RuntimeService::open(&wal, &setup, QUEUE).unwrap();
        service
            .managed_install(
                &signed_install_identity(&hub_key, &coglet, proof),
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
    let handler = Arc::new(
        DeviceHandler::new(
            config.clone(),
            authority.clone(),
            root.path().join("no-git-validator"),
            Arc::new(|| Some(10)),
        )
        .unwrap(),
    );
    let serving_hub = tokio::spawn(hub_session.clone().serve(Arc::new(Enrollment)));
    let serving_device = tokio::spawn(device_session.clone().serve(handler.clone()));
    let enroll = json!({"method":"hub.enroll","target":null,"correlation_id":"01".repeat(16),"params":{"invite":null,"offer":{"versions":["2.0"]}},"timeout_ms":10000});
    assert_eq!(
        device_session.request(enroll).await.unwrap()["result"]["selection"]["version"],
        "2.0"
    );

    let service = handler
        .share_service(&coglet)
        .unwrap_or_else(|| handler.open_service(&coglet, &setup).unwrap());
    let (original, base, _) = service.lock().unwrap().managed_patch_basis().unwrap();
    let private = request(
        &coglet,
        &actor,
        "manage.write",
        20,
        json!({"path":"/data/notes/note","text":"private λ","expected_hash":_initial_hash}),
    );
    assert_eq!(
        hub_session.request(private).await.unwrap()["result"]["state"],
        "applied"
    );
    let wasm=wat::parse_str("(module (memory (export \"memory\") 1 2) (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0) (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))").unwrap();
    let record = json!({"version":"2.0","source_tree":"aa".repeat(32),"recipe_sha256":"bb".repeat(32),"policy_sha256":"cc".repeat(32),"transform_sha256":"dd".repeat(32),"original_sha256":digest(&wasm),"rewritten_sha256":digest(&wasm)});
    let mut files = original.clone();
    files.insert("bin/step.wasm".into(), hex::encode(wasm));
    let mut manifest = setup["manifest"].clone();
    manifest["subscriptions"] = json!([]);
    manifest["required_capabilities"] = json!([]);
    manifest["exclusive_outputs"] = json!([]);
    files.insert(
        "manifest.json".into(),
        hex::encode(serde_json::to_vec(&manifest).unwrap()),
    );
    files.insert(
        "build/provenance.cbor".into(),
        hex::encode(coglet_proto::wire::encode(&record).unwrap()),
    );
    files.insert("payload".into(), hex::encode(vec![8; 80000]));
    let bytes = code_patch(&hub_key, &coglet, &base, &files, 2);
    let req = patch_request(&coglet, &actor, 21, &bytes);
    let terminal = hub_session
        .patch(req.clone(), &mut bytes.as_slice())
        .await
        .unwrap();
    assert_eq!(terminal["result"]["state"], "applied", "{terminal}");
    assert_eq!(
        hub_session
            .patch(req.clone(), &mut bytes.as_slice())
            .await
            .unwrap(),
        terminal
    );
    let tree = coglet_proto::manage_patch::code_tree_hash(&files).unwrap();
    assert_eq!(service.lock().unwrap().managed_status()["live_tree"], tree);
    assert_eq!(service.lock().unwrap().managed_status()["generation"], 2);
    assert!(!service.lock().unwrap().code_pending());
    assert_eq!(
        service
            .lock()
            .unwrap()
            .receiver_read("/data/notes/note", 0, 64)
            .unwrap()["text"],
        "private λ"
    );
    for (id, base, generation) in [(22, base.as_str(), 3), (23, tree.as_str(), 2)] {
        let bad = code_patch(&hub_key, &coglet, base, &files, generation);
        let response = hub_session
            .patch(
                patch_request(&coglet, &actor, id, &bad),
                &mut bad.as_slice(),
            )
            .await
            .unwrap();
        assert_eq!(response["result"]["state"], "failed", "{response}");
        assert_eq!(response["result"]["error"]["code"], "conflict");
    }
    let db = rusqlite::Connection::open(root.path().join("authority.db")).unwrap();
    db.execute_batch("CREATE TRIGGER interrupt_patch_sql BEFORE UPDATE OF receipt ON proto_patch_operations WHEN NEW.operation_id='00000000000000000000000000000018' BEGIN SELECT RAISE(ABORT,'interrupted mirror'); END;").unwrap();
    files.insert("later".into(), hex::encode("second cut"));
    let second = code_patch(&hub_key, &coglet, &tree, &files, 3);
    let req2 = patch_request(&coglet, &actor, 24, &second);
    let interrupted = hub_session
        .patch(req2.clone(), &mut second.as_slice())
        .await
        .unwrap();
    assert_eq!(interrupted["error"]["code"], "unavailable", "{interrupted}");
    let count_before: i64 = db
        .query_row("SELECT COUNT(*) FROM proto_patch_audit", [], |r| r.get(0))
        .unwrap();
    assert_eq!(service.lock().unwrap().managed_status()["generation"], 3);
    assert!(service.lock().unwrap().code_pending());
    assert_eq!(db.query_row("SELECT json_extract(receipt,'$.state') FROM proto_patch_operations WHERE operation_id=?1",[req2["correlation_id"].as_str().unwrap()],|r|r.get::<_,String>(0)).unwrap(),"queued");
    db.execute_batch("DROP TRIGGER interrupt_patch_sql;")
        .unwrap();
    authority.revoke_peer(hub.id()).unwrap();
    // No private drain and no retransmission: the device-owned driver must
    // recover original SQL custody and release the scheduler fence itself.
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let state: String = db.query_row("SELECT json_extract(receipt,'$.state') FROM proto_patch_operations WHERE operation_id=?1",[req2["correlation_id"].as_str().unwrap()],|r|r.get(0)).unwrap();
            if state == "applied" && !service.lock().unwrap().code_pending() { break; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("owned driver did not reconcile original patch");
    assert!(!service.lock().unwrap().code_pending());
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM proto_patch_audit", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        count_before + 1
    );
    assert_eq!(
        db.query_row("SELECT generation FROM proto_patch_watermarks", [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap(),
        "3"
    );
    serving_device.abort();
    serving_hub.abort();
    let _ = serving_device.await;
    let _ = serving_hub.await;
    drop(service);
    drop(handler);
    let store = open_retired_wal(&wal);
    assert_eq!(
        store.state().unwrap()["completed_segments"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    drop(store);
    let reopened = RuntimeService::open(&wal, &setup, QUEUE).unwrap();
    let (recovered, _, generation) = reopened.managed_patch_basis().unwrap();
    assert_eq!(recovered, files);
    assert_eq!(generation, 3);
    assert_eq!(
        reopened.receiver_read("/data/notes/note", 0, 64).unwrap()["text"],
        "private λ"
    );
    assert_eq!(
        reopened
            .managed_receipt_for(req2["correlation_id"].as_str().unwrap(), &actor, None)
            .unwrap()
            .1["state"],
        "applied"
    );
    drop(reopened);
    drop(hub_session);
    drop(device_session);
    hub.close().await;
    device.close().await;
}
