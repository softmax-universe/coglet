//! Real signed receiver install + current Authority + opaque native/Store join.
//! The assigned SQL row is a fixture, NOT a peering/daemon recovery proof.
use super::*;
use coglet_hub::{
    Store,
    memory_boundary::Witness,
    peering::{AuthorityLayer, OriginBinding, PeerLinkPin, PeerRoutePin},
    work_router::{WitnessPin, WorkLink, WorkRole},
};
use rusqlite::params;

fn unix_now() -> Option<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|t| t.as_secs())
}
fn hash(v: &Value) -> String {
    coglet_runtime::digest(&coglet_runtime::cbor(v).unwrap())
}
fn witness(e: &Env, method: &str) -> Witness {
    Witness {
        hub: e.config.hub,
        device: e.config.device,
        target: e.coglet.clone(),
        scope: Scope {
            actor: e.actor.clone(),
            ticket: Some(e.ticket.clone()),
        },
        grant: Grant {
            method: method.into(),
            target: Some(e.coglet.clone()),
            generation: GRANT_GEN,
            expires: T0 + 100_000,
        },
        delegation_generation: DELEGATION_GEN,
    }
}
fn assigned(e: &Env, store: &mut Store) -> (Value, WorkLink) {
    let w = witness(e, "hub.inbox");
    let local = format!("hub:{}", e.config.hub);
    let remote = format!("hub:{}", key(187, 1).public());
    let origin = format!("coglet:{}", key(187, 3).public());
    let link = WorkLink {
        role: WorkRole::Executor,
        household: "7".repeat(32),
        local_router: local.clone(),
        remote_router: remote.clone(),
        origin: origin.clone(),
        owner: origin.clone(),
        executor: e.coglet.clone(),
        send_actor: "a".repeat(64),
        recv_actor: "b".repeat(64),
        send_ticket: None,
        recv_ticket: None,
        private: None,
        clock_offset: 0,
        witness: WitnessPin::of(&w),
    };
    store
        .peering_pin_link(&PeerLinkPin {
            household: link.household.clone(),
            local_router: local.clone(),
            remote_router: remote.clone(),
            attending: remote.clone(),
        })
        .unwrap();
    for cap in ["intent.request", "intent.cancel", "intent.report"] {
        let report = cap == "intent.report";
        store
            .peering_pin_route(&PeerRoutePin {
                household: link.household.clone(),
                sender: if report {
                    local.clone()
                } else {
                    remote.clone()
                },
                receiver: if report {
                    remote.clone()
                } else {
                    local.clone()
                },
                origin: if report {
                    e.coglet.clone()
                } else {
                    origin.clone()
                },
                target: if report {
                    origin.clone()
                } else {
                    e.coglet.clone()
                },
                capability: cap.into(),
            })
            .unwrap();
        for layer in AuthorityLayer::ALL {
            store.peering_set_layer_grant(layer, cap, true).unwrap();
        }
    }
    store
        .peering_pin_origin_binding(&OriginBinding {
            sender: remote,
            origin: origin.clone(),
            actor: link.recv_actor.clone(),
            ticket: None,
        })
        .unwrap();
    store.work_router_pin_link(&link).unwrap();
    let request = json!({"request":"1".repeat(32),"owner":origin,"executor":e.coglet,"turn":"2".repeat(32),"call":"3".repeat(32),"epoch":16,"deadline":378159776747_u64,"kind":"remember","text":"synthetic retirement control"});
    let db = rusqlite::Connection::open(&e.authority_path).unwrap();
    db.execute("INSERT INTO work_router_items(role,request,link,digest,body,state,attempted,witness_digest,deadline,local_deadline) VALUES('executor',?1,?2,?3,?4,'assigned',1,?5,'378159776747','378159776747')",params![request["request"].as_str().unwrap(),hash(&json!(["executor",link.household,link.local_router,link.remote_router,link.origin,link.owner,link.executor])),hash(&request),serde_json::to_string(&request).unwrap(),hash(&serde_json::to_value(WitnessPin::of(&w)).unwrap())]).unwrap();
    (request, link)
}
fn rows(e: &Env) -> Vec<Vec<Value>> {
    let db = rusqlite::Connection::open(&e.authority_path).unwrap();
    let mut stmt=db.prepare("SELECT role,request,link,digest,body,state,cancel,attempted,witness_digest,deadline,local_deadline,terminal,terminal_digest,remote_terminal FROM work_router_items ORDER BY role,request").unwrap();
    stmt.query_map([], |r| {
        Ok((0..14)
            .map(|i| match r.get_ref(i).unwrap() {
                rusqlite::types::ValueRef::Null => Value::Null,
                rusqlite::types::ValueRef::Integer(n) => json!(n),
                rusqlite::types::ValueRef::Text(s) => json!(std::str::from_utf8(s).unwrap()),
                _ => panic!("unexpected row type"),
            })
            .collect())
    })
    .unwrap()
    .collect::<std::result::Result<_, _>>()
    .unwrap()
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_retirement_store_signed_install_authority_crash_retry_and_immutable_original()
-> Result<()> {
    let mut options = Options {
        canonical_hub_store: true,
        manage: true,
        native_schedule: false,
        ..Options::default()
    };
    options
        .delegation_methods
        .extend(["hub.inbox", "manage.write"]);
    let mut e = Env::new(186, options).await?;
    e.retire_handler().await;
    let raw = include_str!("../../../../spec/catalogs/intent.catalog.v2.json");
    e.config.targets.insert(
        e.coglet.clone(),
        serde_json::from_value(json!({
            "grant_generation":GRANT_GEN,"delegation_generation":DELEGATION_GEN,
            "manage":{"read_paths":["/data/","@step/"],"write_paths":["/data/notes/"]},
            "trusted_extension_catalog":{"json":raw,"sha256":coglet_runtime::digest(raw.as_bytes())}
        }))?,
    );
    e.reopen_handler(false).await;
    let bundle = e.bundle(1, None, &[]);
    assert_eq!(e.push(&bundle).await["result"]["state"], "applied");
    let delegation = e.delegation();
    assert_eq!(
        e.install(&bundle.initial, &delegation).await["result"]["state"],
        "applied"
    );
    let wal = e.retire_handler().await;
    let h = DeviceHandler::new_for_work_recovery(
        e.config.clone(),
        Authority::open(&e.authority_path)?,
        validator_path(),
        Arc::new(unix_now),
    )?;
    let admission = h.admit_original_work_retirement(&e.coglet).await?;
    let mut store = Store::open(&e.authority_path)?;
    let (request, link) = assigned(&e, &mut store);
    let rid = request["request"].as_str().unwrap();
    let original = rows(&e);
    let before = std::fs::read(&wal)?;
    let operator = witness(&e, "manage.write");
    // Missing current time and a foreign scope must not install a native barrier.
    assert!(
        store
            .work_router_retire_unknown(rid, &operator, "control", &h, &admission, || None)
            .is_err()
    );
    let mut foreign = witness(&e, "manage.write");
    foreign.scope.actor = format!("hub:{}", key(187, 9).public());
    assert!(
        store
            .work_router_retire_unknown(rid, &foreign, "control", &h, &admission, unix_now)
            .is_err()
    );
    assert_eq!(std::fs::read(&wal)?, before);
    // Store commit failure after the real native barrier must retain the latter.
    let db = rusqlite::Connection::open(&e.authority_path)?;
    db.execute_batch("CREATE TRIGGER refuse_retirement BEFORE INSERT ON work_router_retirements BEGIN SELECT RAISE(ABORT,'fixture commit failure'); END;")?;
    assert!(
        store
            .work_router_retire_unknown(rid, &operator, "control", &h, &admission, unix_now)
            .is_err()
    );
    let barrier = std::fs::read(&wal)?;
    assert!(
        barrier != before,
        "native barrier must survive Store insert refusal"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM work_router_retirements", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    assert_eq!(rows(&e), original);
    db.execute_batch("DROP TRIGGER refuse_retirement")?;
    drop(admission);
    drop(h);
    drop(store);
    // Opt-in local subprocess qualification: build coglet-hub first and pass its
    // exact absolute path. Default CI still exercises the supported Store API.
    if let Some(binary) = std::env::var_os("COGLET_WORK_RECOVERY_BIN") {
        use std::os::unix::fs::PermissionsExt;
        let router = e.root.join("router.json");
        let recovery = e.root.join("recovery.json");
        let target = json!({"grant_generation":GRANT_GEN,"delegation_generation":DELEGATION_GEN,
            "manage":{"read_paths":["/data/","@step/"],"write_paths":["/data/notes/"]},
            "trusted_extension_catalog":{"json":raw,"sha256":coglet_runtime::digest(raw.as_bytes())}});
        for (path, bytes) in [
            (
                e.root.join("hub.key"),
                hex::encode(e.hub_key.to_bytes()).into_bytes(),
            ),
            (
                router.clone(),
                serde_json::to_vec(&json!({
                "hub":e.config.hub.to_string(),"device":e.config.device.to_string(),
                "wal_root":e.config.wal_root,"quarantine":e.config.quarantine,
                "catalog":e.config.catalog,"grants":e.config.grants,
                "authority_path":e.authority_path,"validator_path":validator_path(),
                "identity_path":e.root.join("unused.key"),"hub_addr":"127.0.0.1:1",
                "targets":{e.coglet.clone():target}}))?,
            ),
            (
                recovery.clone(),
                serde_json::to_vec(&json!({"router_config":router,
                "request":rid,"operator":WitnessPin::of(&operator),"reason":"control"}))?,
            ),
        ] {
            std::fs::write(&path, bytes)?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        let out = std::process::Command::new(binary)
            .arg("retire-work")
            .arg(&e.root)
            .arg(&recovery)
            .output()?;
        assert!(
            out.status.success(),
            "CLI refused: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let result: Value = serde_json::from_slice(&out.stdout)?;
        assert_eq!(result["administrative_disposition"], "retired_unknown");
        assert_eq!(result["execution_evidence"], "unknown");
        assert_eq!(rows(&e), original);
        assert_eq!(std::fs::read(&wal)?, barrier);
        eprintln!("executed real retire-work subprocess with original native barrier and Store");
    }
    let h = DeviceHandler::new_for_work_recovery(
        e.config.clone(),
        Authority::open(&e.authority_path)?,
        validator_path(),
        Arc::new(unix_now),
    )?;
    let admission = h.admit_original_work_retirement(&e.coglet).await?;
    let mut store = Store::open(&e.authority_path)?;
    let receipt =
        store.work_router_retire_unknown(rid, &operator, "control", &h, &admission, unix_now)?;
    assert_eq!(
        receipt,
        json!({"request":rid,"administrative_disposition":"retired_unknown","execution_evidence":"unknown","remote_settlement":"not_established"})
    );
    let audit = store.audit()?;
    assert_eq!(
        store.work_router_retire_unknown(rid, &operator, "control", &h, &admission, unix_now)?,
        receipt
    );
    assert_eq!(store.audit()?, audit);
    assert_eq!(std::fs::read(&wal)?, barrier);
    assert_eq!(rows(&e), original);
    // A second otherwise-valid request must not create an unrestartable set.
    // Use an isolated Store snapshot, retaining actual original native custody.
    let second_dir = tempfile::tempdir()?;
    let second_path = second_dir.path().join("kernel.db");
    db.execute("VACUUM INTO ?1", [second_path.to_str().unwrap()])?;
    let second_db = rusqlite::Connection::open(&second_path)?;
    let mut second = request.clone();
    second["request"] = json!("4".repeat(32));
    let second_id = second["request"].as_str().unwrap();
    second_db.execute("INSERT INTO work_router_items(role,request,link,digest,body,state,attempted,witness_digest,deadline,local_deadline) SELECT role,?1,link,?2,?3,state,attempted,witness_digest,deadline,local_deadline FROM work_router_items WHERE request=?4",params![second_id,hash(&second),serde_json::to_string(&second)?,rid])?;
    let mut second_store = Store::open(&second_path)?;
    let second_before = std::fs::read(&second_path)?;
    let second_audit = second_store.audit()?;
    assert!(
        second_store
            .work_router_retire_unknown(second_id, &operator, "control", &h, &admission, unix_now)
            .is_err()
    );
    assert_eq!(std::fs::read(&wal)?, barrier);
    assert_eq!(second_store.audit()?, second_audit);
    assert_eq!(std::fs::read(&second_path)?, second_before);
    assert_eq!(
        second_db.query_row("SELECT count(*) FROM work_router_retirements", [], |r| r
            .get::<_, i64>(0))?,
        1
    );
    assert!(
        store
            .work_router_retire_unknown(rid, &operator, "changed reason", &h, &admission, || Some(
                T0
            ))
            .is_err()
    );
    assert!(
        store
            .work_router_assign(
                rid,
                true,
                &coglet_hub::work_router::WorkClock {
                    unix_s: Some(T0),
                    logical_us: Some(100)
                }
            )
            .is_err()
    );
    assert!(store.work_router_expire(Some(u64::MAX))?.is_empty());
    assert_eq!(rows(&e), original);
    assert_eq!(link.witness.method, "hub.inbox");
    let raw: String = db.query_row("SELECT binding FROM work_router_retirements", [], |r| {
        r.get(0)
    })?;
    let binding: coglet_runtime::WorkRetirementBinding = serde_json::from_str(&raw)?;
    drop(admission);
    drop(h);
    e.reopen_handler(true).await;
    use std::os::unix::fs::PermissionsExt;
    let socket_dir = e.root.join("verify");
    std::fs::create_dir(&socket_dir)?;
    std::fs::set_permissions(&socket_dir, std::fs::Permissions::from_mode(0o700))?;
    let socket = std::fs::canonicalize(&socket_dir)?.join("barrier.sock");
    let uid = unsafe { libc::geteuid() };
    let handler = e.handler.as_ref().unwrap();
    let worker = handler
        .start_work_barrier_endpoint(coglet_runtime::WorkBarrierProfile {
            socket: socket.clone(),
            uid,
            target: e.coglet.clone(),
        })
        .await?;
    let endpoint = coglet_runtime::WorkBarrierEndpoint { socket, uid };
    let mut changed = binding.clone();
    changed.local_deadline += 1;
    assert!(coglet_runtime::VerifiedWorkBarrier::acquire(&endpoint, &changed).is_err());
    let verified = coglet_runtime::VerifiedWorkBarrier::acquire(&endpoint, &binding)?;
    let service = handler.share_service(&e.coglet).unwrap();
    assert!(
        service.try_lock().is_err(),
        "original native lock retained through Store commit interval"
    );
    verified.finish()?;
    let released = std::time::Instant::now() + Duration::from_secs(1);
    loop {
        if service.try_lock().is_ok() {
            break;
        }
        assert!(
            std::time::Instant::now() < released,
            "finish must release original coordinator"
        );
        std::thread::yield_now();
    }
    // Real public peering Service::open against the SAME Store/Authority file,
    // joined to the actual original native coordinator (no serialized proof).
    let open = |epoch: &str, enabled: bool| {
        let mut drive = json!({"epoch":epoch,"initial_logical_us":100,
            "peers":{link.remote_router.clone():{"receiver_clock_offset":0}}});
        if enabled {
            drive["work_barrier"] = json!({"socket":endpoint.socket,"uid":uid});
        }
        let settings = serde_json::from_value(json!({"links":[{
            "household":link.household,"local_router":link.local_router,
            "remote_router":link.remote_router,"attending":link.remote_router}],"drive":drive}))
        .unwrap();
        coglet_hub::peering_service::Service::open(&e.root, e.config.hub, settings)
    };
    let epoch = "9".repeat(32);
    assert!(
        open(&epoch, false).is_err(),
        "relation without live proof refuses"
    );
    open(&epoch, true)
        .map_err(|e| format!("exact live original barrier must permit epoch: {e:?}"))?;
    assert!(open(&epoch, true).is_err(), "used epoch remains consumed");
    let next = "8".repeat(32);
    let a = Authority::open(&e.authority_path)?;
    // Unrelated-pending control uses a separate SQLite snapshot, never edits or
    // erases the original permanent row to reset the positive-control Store.
    let negative = tempfile::tempdir()?;
    let snapshot = negative.path().join("kernel.db");
    db.execute("VACUUM INTO ?1", [snapshot.to_str().unwrap()])?;
    let other = rusqlite::Connection::open(snapshot)?;
    other.execute("INSERT INTO work_router_items(role,request,link,digest,body,state,attempted,witness_digest,deadline,local_deadline) SELECT role,'unrelated',link,digest,body,state,attempted,witness_digest,deadline,local_deadline FROM work_router_items WHERE request=?1",[rid])?;
    let settings = serde_json::from_value(json!({"links":[{
        "household":link.household,"local_router":link.local_router,"remote_router":link.remote_router,"attending":link.remote_router}],
        "drive":{"epoch":next,"initial_logical_us":100,"peers":{link.remote_router.clone():{"receiver_clock_offset":0}},
            "work_barrier":{"socket":endpoint.socket,"uid":uid}}}))?;
    assert!(
        coglet_hub::peering_service::Service::open(negative.path(), e.config.hub, settings)
            .is_err(),
        "unrelated pending assignment still refuses"
    );
    a.revoke_delegation(e.config.hub, &e.coglet)?;
    assert!(
        open(&next, true).is_err(),
        "current original consumer authority is required at restart"
    );
    assert_eq!(rows(&e), original);
    assert_eq!(std::fs::read(&wal)?, barrier);
    drop(worker);
    assert!(coglet_runtime::VerifiedWorkBarrier::acquire(&endpoint, &binding).is_err());
    Ok(())
}
