//! Current patch custody oracles and a real SQL completion-failure seam.
use super::*;

pub(super) fn db(env: &Env) -> rusqlite::Connection {
    rusqlite::Connection::open(env.root.join("authority.sqlite")).unwrap()
}

pub(super) fn hold_completion(env: &Env) {
    db(env).execute_batch("CREATE TRIGGER test_hold_patch_audit BEFORE INSERT ON proto_patch_audit BEGIN SELECT RAISE(ABORT,'test completion interruption'); END;").unwrap();
}

/// Keep exactly one original queued while an independently signed newer root
/// completes through the unmodified production receiver.
pub(super) fn hold_original_completion(env: &Env, id: &str) {
    let quoted = id.replace('\'', "''");
    db(env).execute_batch(&format!("CREATE TRIGGER test_hold_patch_audit BEFORE INSERT ON proto_patch_audit WHEN NEW.operation_id='{quoted}' BEGIN SELECT RAISE(ABORT,'test original completion interruption'); END;")).unwrap();
}

pub(super) fn sql_receipt(env: &Env, id: &str) -> Value {
    let text: String = db(env)
        .query_row(
            "SELECT receipt FROM proto_patch_operations WHERE operation_id=?1",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    serde_json::from_str(&text).unwrap()
}

pub(super) fn release_completion(env: &Env) {
    db(env)
        .execute_batch("DROP TRIGGER test_hold_patch_audit")
        .unwrap();
}

/// Excludes only the mutable terminal receipt; every original authority byte is
/// compared again after recovery. No expected receipt is synthesized here.
pub(super) fn original(env: &Env, request: &Value, patch: &PatchFixture) -> Value {
    original_at(
        env,
        request,
        patch,
        &env.root.join("authority.sqlite"),
        &env.endpoint.id().to_string(),
    )
}

pub(super) fn original_at(
    env: &Env,
    request: &Value,
    patch: &PatchFixture,
    path: &Path,
    device: &str,
) -> Value {
    let id = request["correlation_id"].as_str().unwrap();
    let found = rusqlite::Connection::open(path).unwrap().query_row(
        "SELECT peer,target,digest,request,patch,grant_generation,delegation_generation,device FROM proto_patch_operations WHERE operation_id=?1",
        [id],
        |r| Ok(json!({"peer":r.get::<_,String>(0)?,"target":r.get::<_,String>(1)?,
            "digest":r.get::<_,String>(2)?,"request":r.get::<_,String>(3)?,
            "patch":hex::encode(r.get::<_,Vec<u8>>(4)?),"grant":r.get::<_,String>(5)?,
            "delegation":r.get::<_,String>(6)?,"device":r.get::<_,String>(7)?})),
    ).unwrap();
    assert_eq!(found["peer"], env.hub.id().to_string());
    assert_eq!(found["target"], env.coglet);
    assert_eq!(
        serde_json::from_str::<Value>(found["request"].as_str().unwrap()).unwrap(),
        *request
    );
    assert_eq!(found["patch"], hex::encode(&patch.bytes));
    let op = coglet_proto::authority::patches::PatchOperation::new(env.hub.id(), request).unwrap();
    assert_eq!(found["digest"], op.intent());
    assert_eq!(found["grant"], GRANT_GEN.to_string());
    assert_eq!(found["delegation"], DELEGATION_GEN.to_string());
    assert_eq!(found["device"], device);
    found
}

pub(super) fn audit(env: &Env, request: &Value, patch: &PatchFixture, terminal: &Value) -> Value {
    let found = db(env).query_row(
        "SELECT digest,actor,ticket,generation,revision,outcome,completed_at FROM proto_patch_audit WHERE operation_id=?1",
        [request["correlation_id"].as_str().unwrap()],
        |r| Ok(json!({"digest":r.get::<_,String>(0)?,"actor":r.get::<_,String>(1)?,
            "ticket":r.get::<_,Option<String>>(2)?,"generation":r.get::<_,String>(3)?,
            "revision":r.get::<_,String>(4)?,"outcome":r.get::<_,String>(5)?,"completed_at":r.get::<_,String>(6)?})),
    ).unwrap();
    let signed = coglet_proto::manage_patch::Patch::decode(&patch.bytes).unwrap();
    assert_eq!(found["digest"], original(env, request, patch)["digest"]);
    assert_eq!(found["actor"], request["context"]["actor"]);
    assert_eq!(found["ticket"], request["context"]["ticket"]);
    assert_eq!(
        found["generation"],
        signed.value()["generation"].as_u64().unwrap().to_string()
    );
    assert_eq!(found["revision"], patch.tip);
    assert_eq!(
        serde_json::from_str::<Value>(found["outcome"].as_str().unwrap()).unwrap(),
        *terminal
    );
    found
}

/// Join the old handler's clock owner, including an already-upgraded detached
/// recovery worker. Preinstall has no coordinator/WAL for retire_handler to join.
/// Keep the SQL completion fault armed until this returns so that old recovery
/// cannot consume the queued original before the new handler observes it.
pub(super) async fn retire_before_patch_recovery(env: &mut Env) {
    let old_reads = Arc::downgrade(&env.reads);
    env.retire_handler().await;
    env.reads = Arc::new(AtomicU64::new(0));
    tokio::time::timeout(Duration::from_secs(5), async {
        while old_reads.strong_count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("old patch recovery releases its clock owner");
}

/// Call only after retiring the prior handler. A per-handler counter prevents
/// an old recovery task's final clock sample from satisfying the new attempt.
pub(super) async fn reopen_after_patch_attempt(env: &mut Env) {
    env.reads = Arc::new(AtomicU64::new(0));
    env.reopen_handler(true).await;
    // An uninstalled startup has no other clock consumer. Observe recovery's
    // authority sample before any RPC, then wait for its SQL writer to exit.
    tokio::time::timeout(Duration::from_secs(5), async {
        while env.reads.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("queued recovery actually rechecks authority");
    let db = db(env);
    coglet_common::sqlite::busy_timeout(&db, Duration::from_secs(5)).unwrap();
    db.execute_batch("BEGIN IMMEDIATE; ROLLBACK;").unwrap();
}

/// Test-local panic at the trusted-clock callback AFTER independently visible
/// COMMITTED admission of this exact ID. The read-only connection never reenters
/// Authority. Tokio catches the blocking worker's panic; its SQL transaction
/// rolls back before a code effect, and that poisoned owner is retired before
/// recovery with a fresh Authority. No production fault switch is introduced.
/// This is handler recovery, NOT wire-QUEUED/daemon-death or a concurrent revoke.
pub(super) async fn interrupt_installed_completion(env: &mut Env, id: &str) -> Clock {
    env.retire_handler().await;
    let path = env.root.join("authority.sqlite");
    let id = id.to_owned();
    let clock = env.clock.clone();
    let attempts = Arc::new(AtomicU64::new(0));
    let observed = attempts.clone();
    let handler = DeviceHandler::new(
        env.config.clone(),
        Authority::open(&path).unwrap(),
        validator_path(),
        Arc::new(move || {
            let db = rusqlite::Connection::open_with_flags(
                &path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            ).unwrap();
            let queued: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM proto_patch_operations WHERE operation_id=?1 AND json_extract(receipt,'$.state')='queued')",
                [&id], |r| r.get(0),
            ).unwrap();
            if queued {
                observed.fetch_add(1, Ordering::SeqCst);
                panic!("test post-admission pre-effect interruption");
            }
            Some(clock.load(Ordering::SeqCst))
        }),
    ).unwrap();
    env.serve = tokio::spawn(serve(env.device_session.clone(), handler.clone()));
    env.handler = Some(handler);
    attempts
}

pub(super) async fn wait_terminal_sql(env: &Env, id: &str) -> Value {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let receipt = sql_receipt(env, id);
            if receipt["state"] != "queued" {
                break receipt;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("original operation autonomously reaches its own terminal receipt")
}

pub(super) fn assert_no_private_state(env: &Env) {
    assert!(
        env.handler
            .as_ref()
            .unwrap()
            .share_service(&env.coglet)
            .is_none()
    );
    assert!(
        !env.config
            .wal_root
            .join(coglet_runtime::digest(env.coglet.as_bytes()))
            .exists()
    );
}

pub(super) fn request(env: &mut Env, patch: &PatchFixture) -> Value {
    env.request(
        "manage.patch",
        json!({"size":patch.bytes.len(), "sha256":hex::encode(Sha256::digest(&patch.bytes))}),
    )
}

pub(super) async fn send(env: &Env, request: &Value, patch: &PatchFixture) -> Value {
    env.session
        .patch(request.clone(), &mut patch.bytes.as_slice())
        .await
        .unwrap()
}

/// Read only after retiring the actual coordinator, never from a WAL copy.
pub(super) fn cuts(wal: &Path) -> (Value, Vec<Value>) {
    let store = coglet_runtime::DurableStore::open(wal).unwrap();
    let state = store.state().unwrap().clone();
    let cuts = state["completed_segments"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| !s["code_revision"].is_null())
        .map(|s| s["code_revision"].clone())
        .collect();
    (state, cuts)
}
