/// ABI 0.1 stays closed: a JSON frame cannot carry a 0.2 record, and the exact
/// byte frame refuses tampering.
#[test]
fn wal_keeps_zero_one_closed_and_database_bytes_exact() {
    let (engine, fx, _) = mock();
    let mut db = fx.db();
    let mut service = fx.service();
    service.enqueue(fx.event(0)).unwrap();
    fx.step(&mut service, &mut db, &engine, None)
        .unwrap()
        .unwrap();
    let frames = fx.journal(&service);
    let projection = service.records()[0].clone();
    drop((service, db));
    let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let mut store = DurableStore::open(&dir.path().join("w.wal")).unwrap();
    assert!(store.commit(&json!({}), Some(&projection)).is_err());
    let mut tampered = frames[0].clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 1;
    assert!(store.commit_database(&json!({}), &tampered).is_err());
    store.commit_database(&json!({}), &frames[0]).unwrap();
    drop(store);
    let store = DurableStore::open(&dir.path().join("w.wal")).unwrap();
    assert_eq!(store.database_record_bytes(0).as_deref(), Some(&frames[0][..]));
    assert_eq!(store.records()[0], projection);
}

/// A deployment whose manifest or grants differ from the durable runtime's
/// manifest and the attempt's context grants is refused before any fence.
#[test]
fn deployment_pins_must_match_runtime_manifest_and_context_grants() {
    let (engine, fx, _) = mock();
    let mut db = fx.db();
    let mut service = fx.service();
    service.enqueue(fx.event(0)).unwrap();
    let mut fx = fx;
    let good = (fx.manifest.clone(), fx.grants.clone());
    for field in ["catalog_hash", "schema_min"] {
        fx.manifest = good.0.clone();
        fx.manifest["database"][field] = if field == "schema_min" {
            json!(0)
        } else {
            json!("sha256:".to_string() + "0".repeat(64).as_str())
        };
        let error = fx.step(&mut service, &mut db, &engine, None).unwrap_err();
        assert!(error.contains("manifest"), "{field}: {error}");
        assert!(!service.has_unresolved_attempt());
        assert_eq!(service.queued(), 1);
    }
    fx.manifest = good.0.clone();
    fx.grants = good
        .1
        .iter()
        .filter(|g| *g != "db.write")
        .cloned()
        .collect();
    let error = fx.step(&mut service, &mut db, &engine, None).unwrap_err();
    assert!(error.contains("grants"), "{error}");
    assert!(!service.has_unresolved_attempt());
    fx.grants = good.1;
    assert!(
        fx.step(&mut service, &mut db, &engine, None)
            .unwrap()
            .is_some()
    );
}

/// Poison is observed explicitly: a guest returning zero after a typed failed
/// call yields guest_return/conflict, not a trap/unavailable abort.
#[test]
fn poisoned_unit_with_zero_return_is_guest_return_conflict() {
    let steps: Plan = vec![vec![
        ("db", statement("missing")),
        ("db", statement("scan")),
    ]];
    let fx = Fx::new(wasm(&steps), coglet_engine_wamr::COMPUTE_MODE);
    let engine = Wamr::interpreter().allow_db();
    let (_db, _service, result) = first_step(&fx, &engine);
    let record = &result["journal"];
    assert_eq!(record["status"], "aborted");
    assert_eq!(record["failure"]["kind"], "guest_return");
    assert_eq!(record["failure"]["error"]["code"], "conflict");
}

/// Post-fence host metadata (clock anchor, new events) survives committed
/// recovery; only the attempt's own prefix is consumed.
#[test]
fn committed_recovery_preserves_post_fence_host_metadata() {
    let (engine, fx, _) = mock();
    let mut db = fx.db();
    let mut service = fx.service();
    service.enqueue(fx.event(0)).unwrap();
    let mut down =
        |_: Publication, _: &StepId| -> Result<(), String> { Err("journal unavailable".into()) };
    assert!(
        fx.step(&mut service, &mut db, &engine, Some(&mut down))
            .unwrap_err()
            .starts_with("held:")
    );
    assert!(service.has_unresolved_attempt());
    service.supervised_now().unwrap();
    service.enqueue(fx.event(1)).unwrap();
    assert!(matches!(
        service.recover_database(&mut db, None).unwrap(),
        Recovered::RolledForward(_)
    ));
    assert_eq!(service.queued(), 1);
    drop((service, db));
    let store = DurableStore::open(&fx.wal).unwrap();
    let state = store.state().unwrap();
    assert!(
        !state["clock_anchor"].is_null(),
        "post-fence clock anchor lost"
    );
    drop(store);
    assert_eq!(fx.service().queued(), 1);
}

// ---------------------------------------------------------------------------
// Offline replay (`Runtime::replay_database`): exact recorded native results,
// no database/catalog/cursor, mixed call order, sticky divergence, and the
// recovery-abort overlay only after a reproduced clean success.
// ---------------------------------------------------------------------------
const ECHO: &str = "i32.const 65539 i32.load8_u";
const RECORD: &str = "database::db-step-record";
