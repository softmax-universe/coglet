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
    let db = rusqlite::Connection::open(e.root.join("authority.sqlite")).unwrap();
    db.execute("INSERT INTO work_router_items(role,request,link,digest,body,state,attempted,witness_digest,deadline,local_deadline) VALUES('executor',?1,?2,?3,?4,'assigned',1,?5,'378159776747','378159776747')",params![request["request"].as_str().unwrap(),hash(&json!(["executor",link.household,link.local_router,link.remote_router,link.origin,link.owner,link.executor])),hash(&request),serde_json::to_string(&request).unwrap(),hash(&serde_json::to_value(WitnessPin::of(&w)).unwrap())]).unwrap();
    (request, link)
}
fn rows(e: &Env) -> Vec<Vec<Value>> {
    let db = rusqlite::Connection::open(e.root.join("authority.sqlite")).unwrap();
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
        Authority::open(e.root.join("authority.sqlite"))?,
        validator_path(),
        Arc::new(|| Some(T0)),
    )?;
    let admission = h.admit_original_work_retirement(&e.coglet).await?;
    let mut store = Store::open(e.root.join("authority.sqlite"))?;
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
            .work_router_retire_unknown(rid, &foreign, "control", &h, &admission, || Some(T0))
            .is_err()
    );
    assert_eq!(std::fs::read(&wal)?, before);
    // Store commit failure after the real native barrier must retain the latter.
    let db = rusqlite::Connection::open(e.root.join("authority.sqlite"))?;
    db.execute_batch("CREATE TRIGGER refuse_retirement BEFORE INSERT ON work_router_retirements BEGIN SELECT RAISE(ABORT,'fixture commit failure'); END;")?;
    assert!(
        store
            .work_router_retire_unknown(rid, &operator, "control", &h, &admission, || Some(T0))
            .is_err()
    );
    let barrier = std::fs::read(&wal)?;
    assert_ne!(barrier, before);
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
    let h = DeviceHandler::new_for_work_recovery(
        e.config.clone(),
        Authority::open(e.root.join("authority.sqlite"))?,
        validator_path(),
        Arc::new(|| Some(T0)),
    )?;
    let admission = h.admit_original_work_retirement(&e.coglet).await?;
    let mut store = Store::open(e.root.join("authority.sqlite"))?;
    let receipt =
        store.work_router_retire_unknown(rid, &operator, "control", &h, &admission, || Some(T0))?;
    assert_eq!(
        receipt,
        json!({"request":rid,"administrative_disposition":"retired_unknown","execution_evidence":"unknown","remote_settlement":"not_established"})
    );
    let audit = store.audit()?;
    assert_eq!(
        store.work_router_retire_unknown(rid, &operator, "control", &h, &admission, || Some(T0))?,
        receipt
    );
    assert_eq!(store.audit()?, audit);
    assert_eq!(std::fs::read(&wal)?, barrier);
    assert_eq!(rows(&e), original);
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
    // Current original consumer revocation still denies exact administrative retry.
    let a = Authority::open(e.root.join("authority.sqlite"))?;
    a.revoke_delegation(e.config.hub, &e.coglet)?;
    assert!(
        store
            .work_router_retire_unknown(rid, &operator, "control", &h, &admission, || Some(T0))
            .is_err()
    );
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
    assert!(
        service.try_lock().is_ok(),
        "finish releases the original coordinator"
    );
    drop(worker);
    assert!(coglet_runtime::VerifiedWorkBarrier::acquire(&endpoint, &binding).is_err());
    Ok(())
}
