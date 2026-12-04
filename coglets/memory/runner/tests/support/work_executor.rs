use super::*;
use coglet_hub::{
    peering::{AuthorityLayer, OriginBinding, PeerLinkPin, PeerRoutePin},
    work_router::{WitnessPin, WorkClock, WorkLink, WorkRole},
};
use coglet_memory_runner::session::{ProtectedRoot, Session, WorkEntry};
use std::os::unix::fs::PermissionsExt;

fn claim(f: &Fixture, id: &str, text: &str) -> Value {
    let mut store = f.store();
    let local = format!("hub:{}", f.w.hub);
    let remote = format!("hub:{}", SecretKey::generate().public());
    let origin = format!("coglet:{}", SecretKey::generate().public());
    let household = "77".repeat(16);
    let actor = "aa".repeat(32);
    store
        .peering_pin_link(&PeerLinkPin {
            household: household.clone(),
            local_router: local.clone(),
            remote_router: remote.clone(),
            attending: remote.clone(),
        })
        .unwrap();
    store
        .peering_pin_route(&PeerRoutePin {
            household: household.clone(),
            sender: remote.clone(),
            receiver: local.clone(),
            origin: origin.clone(),
            target: f.w.target.clone(),
            capability: "intent.request".into(),
        })
        .unwrap();
    store
        .peering_pin_origin_binding(&OriginBinding {
            sender: remote.clone(),
            origin: origin.clone(),
            actor: actor.clone(),
            ticket: None,
        })
        .unwrap();
    for layer in AuthorityLayer::ALL {
        store
            .peering_set_layer_grant(layer, "intent.request", true)
            .unwrap();
    }
    let link = WorkLink {
        role: WorkRole::Executor,
        household,
        local_router: local,
        remote_router: remote,
        origin: origin.clone(),
        owner: origin.clone(),
        executor: f.w.target.clone(),
        send_actor: "bb".repeat(32),
        send_ticket: None,
        recv_actor: actor,
        recv_ticket: None,
        private: None,
        clock_offset: 0,
        witness: WitnessPin::of(&f.w),
    };
    store.work_router_pin_link(&link).unwrap();
    let request = json!({"request":id,"owner":origin,"executor":f.w.target,"turn":"22".repeat(16),"call":"33".repeat(16),"epoch":1,"deadline":1000000,"kind":"ask","text":text});
    let db = f.db();
    let (link, wd): (String, String) = db
        .query_row(
            "SELECT link,witness_digest FROM work_router_links WHERE role='executor'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    // This fixture seeds already-received custody, not a transport qualification.
    let d = digest(&coglet_proto::wire::encode(&request).unwrap());
    db.execute("INSERT INTO work_router_items(role,request,link,digest,body,state,witness_digest,deadline,local_deadline) VALUES('executor',?1,?2,?3,?4,'claimed',?5,'1000000','1000000')",rusqlite::params![id,link,d,serde_json::to_string(&request).unwrap(),wd]).unwrap();
    request
}
#[test]
fn compiled_work_new_attempt_completed_original_id_read_only_recovery() {
    let _guard = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    f.actor_seed();
    let id = "f1".repeat(16);
    let request = claim(&f, &id, "blue moon");
    let path = f.root.path().join("session");
    std::fs::create_dir(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = unsafe { ProtectedRoot::open(&path) }.unwrap();
    let p = QueryPlan::prepare_actor(
        &f.template,
        &Index::build(1, f.records.clone()).unwrap(),
        &id,
        90,
        "blue moon",
        8,
        &digest(&f.wasm),
        vec![],
    )
    .unwrap();
    let clock = || WorkClock {
        unix_s: Some(11),
        logical_us: Some(100),
    };
    let work = unsafe { WorkEntry::authenticated(&request, true, &clock) };
    let result = Session::create_work(f.store(), root, &f.w, p, &digest(&f.wasm), &work);
    if let Err(e) = &result {
        eprintln!("create_work: {e:?}");
        for table in [
            "work_memory_attempts_v1",
            "work_memory_consumed_v1",
            "scoped_memory_runtime",
            "scoped_memory_capsule_prepared_v1",
        ] {
            eprintln!(
                "{table}: {}",
                f.db()
                    .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r
                        .get::<_, i64>(0))
                    .unwrap()
            );
        }
    }
    let (owner, records, head) = result.unwrap();
    assert!(!records.is_empty());
    drop(owner);
    let wal = std::fs::read_dir(&path)
        .unwrap()
        .map(|v| v.unwrap().path())
        .find(|p| p.file_name().unwrap() != ".memory-session.lock")
        .unwrap();
    let before = std::fs::read(&wal).unwrap();
    let root = unsafe { ProtectedRoot::open(&path) }.unwrap();
    let owner = Session::open(f.store(), root, &digest(&f.wasm));
    let (_, recovered, again) = owner.recover_work(&f.w, &work).unwrap();
    assert_eq!(recovered.len(), records.len());
    assert_eq!(again, head);
    assert_eq!(
        std::fs::read(&wal).unwrap(),
        before,
        "recovery cannot execute or mutate WAL"
    );
    let mut changed = request.clone();
    changed["text"] = json!("different command");
    let altered = unsafe { WorkEntry::authenticated(&changed, true, &clock) };
    let root = unsafe { ProtectedRoot::open(&path) }.unwrap();
    assert!(
        Session::open(f.store(), root, &digest(&f.wasm))
            .recover_work(&f.w, &altered)
            .is_err()
    );
    assert_eq!(std::fs::read(&wal).unwrap(), before);
    std::fs::write(&wal, &before[..before.len() / 2]).unwrap();
    let torn = std::fs::read(&wal).unwrap();
    let root = unsafe { ProtectedRoot::open(&path) }.unwrap();
    assert!(
        Session::open(f.store(), root, &digest(&f.wasm))
            .recover_work(&f.w, &work)
            .is_err()
    );
    assert_eq!(
        std::fs::read(&wal).unwrap(),
        torn,
        "torn WAL cannot be repaired"
    );
    assert_eq!(
        f.db()
            .query_row("SELECT COUNT(*) FROM work_memory_consumed_v1", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
}
