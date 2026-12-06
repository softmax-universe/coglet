// Original WAL plus real SQLite: no new lineage/migration metadata is needed.
fn continuity<E: SharedEngine>(engine: E, fx: Fx, runs: Option<Arc<AtomicUsize>>) {
    use coglet_db::ContinuityError;
    let mut service = fx.service();
    let mut db = service.open_database(fx.root.path()).unwrap();
    let schema = db.schema_pin().unwrap();
    // A provisioned pre-existing pair has no committed witness yet.
    service.verify_database(&db).unwrap();
    service.enqueue(fx.event(0)).unwrap();
    fx.step(&mut service, &mut db, &engine, None)
        .unwrap()
        .unwrap();
    drop((db, service));
    // Quiesced copies; VACUUM includes committed SQLite WAL contents.
    let stale = fx.root.path().join("stale.sqlite3");
    fx.observer()
        .execute("VACUUM INTO ?1", [stale.to_str().unwrap()])
        .unwrap();
    let mut service = fx.service();
    let mut db = service.open_database(fx.root.path()).unwrap();
    assert_eq!(
        service.recover_database(&mut db, None).unwrap(),
        Recovered::Nothing
    );
    service.enqueue(fx.event(1)).unwrap();
    fx.step(&mut service, &mut db, &engine, None)
        .unwrap()
        .unwrap();
    drop((db, service));
    let original = fx.root.path().join("original.sqlite3");
    fx.observer()
        .execute("VACUUM INTO ?1", [original.to_str().unwrap()])
        .unwrap();
    let service = fx.service();
    let db = service.open_database(fx.root.path()).unwrap();
    service.verify_database(&db).unwrap();
    drop((db, service));

    let wal_before = std::fs::read(&fx.wal).unwrap();

    for bad in ["missing", "empty", "foreign", "stale"] {
        std::fs::remove_file(&fx.db_path).unwrap();
        match bad {
            "missing" => {}
            "stale" => {
                std::fs::copy(&stale, &fx.db_path).unwrap();
            }
            _ => {
                let foreign = Fx::new(fx.code.clone(), engine.metadata().compute_mode);
                if bad == "foreign" {
                    let mut s = foreign.service();
                    let mut d = foreign.db();
                    // Same schema/owner/catalog and step key, different decision.
                    let mut event = foreign.event(0);
                    event["correlation_id"] = json!("f".repeat(32));
                    s.enqueue(event).unwrap();
                    foreign
                        .step(&mut s, &mut d, &engine, None)
                        .unwrap()
                        .unwrap();
                    drop((s, d));
                }
                foreign
                    .observer()
                    .execute("VACUUM INTO ?1", [fx.db_path.to_str().unwrap()])
                    .unwrap();
            }
        }
        let before_runs = guest_runs(&runs);
        let mut service = fx.service();
        let error = service.open_database(fx.root.path()).err().unwrap();
        assert_eq!(
            error,
            if bad == "missing" {
                ContinuityError::Unavailable
            } else {
                ContinuityError::Mismatch
            },
            "{bad}"
        );
        if bad == "missing" {
            assert!(!fx.db_path.exists(), "restart must not create DB");
        } else {
            let mut db = Database::open_existing(fx.root.path(), C).unwrap();
            assert_eq!(db.schema_pin().unwrap(), schema, "schema is not origin");
            assert_eq!(service.verify_database(&db), Err(ContinuityError::Mismatch));
            assert!(
                service
                    .recover_database(&mut db, None)
                    .unwrap_err()
                    .contains("database continuity")
            );
            service.enqueue(fx.event(2)).unwrap();
            let queued = std::fs::read(&fx.wal).unwrap();
            assert!(
                fx.step(&mut service, &mut db, &engine, None)
                    .unwrap_err()
                    .contains("database continuity")
            );
            assert!(!service.has_unresolved_attempt());
            assert_eq!(std::fs::read(&fx.wal).unwrap(), queued);
        }
        assert_eq!(guest_runs(&runs), before_runs, "{bad}: no guest");
        drop(service);
        // Reset only the test-added queued event by retaining the original WAL.
        std::fs::write(&fx.wal, &wal_before).unwrap();
        if fx.db_path.exists() {
            std::fs::remove_file(&fx.db_path).unwrap();
        }
        std::fs::copy(&original, &fx.db_path).unwrap();
    }
    // Original pair remains usable and same immutable enqueue key is deduped.
    let mut service = fx.service();
    let mut db = service.open_database(fx.root.path()).unwrap();
    assert_eq!(
        service.recover_database(&mut db, None).unwrap(),
        Recovered::Nothing
    );
    let count = fx.count("outbox");
    service.enqueue(fx.event(2)).unwrap();
    let result = fx
        .step(&mut service, &mut db, &engine, None)
        .unwrap()
        .unwrap();
    assert_eq!(result["journal"]["actions"], json!([]));
    assert_eq!(fx.count("outbox"), count);
}

fn continuity_plan() -> Plan {
    vec![
        plan()[0].clone(),
        vec![("db", statement("scan"))],
        vec![("db", statement("scan")), ("db", enqueue())],
    ]
}

#[test]
fn mock_original_wal_database_continuity() {
    let (engine, fx, runs) = mock_with(continuity_plan(), false);
    continuity(engine, fx, runs);
}
#[test]
fn real_wamr_original_wal_database_continuity() {
    let engine = Wamr::interpreter().allow_db();
    let mut data = String::new();
    let mut body = String::new();
    for (step, calls) in continuity_plan().iter().enumerate() {
        body.push_str(&format!("local.get $step i64.const {step} i64.eq if\n"));
        for (call, (op, raw)) in calls.iter().enumerate() {
            let ptr = 1024 + step * 16384 + call * 2048;
            let escaped = raw.iter().map(|b| format!("\\{b:02x}")).collect::<String>();
            data.push_str(&format!("(data (i32.const {ptr}) \"{escaped}\")"));
            body.push_str(&if *op == "db" {
                format!(
                    "i32.const {ptr} i32.const {} i32.const 65536 i32.const 65540 call $db drop\n",
                    raw.len()
                )
            } else {
                format!("i32.const {ptr} i32.const {} call $emit drop\n", raw.len())
            });
        }
        body.push_str("end\n");
    }
    let code = wat::parse_str(format!(
        r#"(module
        (import "coglet_v0" "db" (func $db (param i32 i32 i32 i32) (result i32)))
        (import "coglet_v0" "emit" (func $emit (param i32 i32) (result i32)))
        (memory (export "memory") 3 3) {data}
        (func (export "abi_alloc") (param i32) (result i32) i32.const 160000)
        (func (export "handle") (param i32 i32) (param $step i64) (param i64 i64) (result i32)
        {body} i32.const 0))"#
    ))
    .unwrap();
    let fx = Fx::new(code, coglet_engine_wamr::COMPUTE_MODE);
    continuity(engine, fx, None);
}

#[test]
fn continuity_checks_original_markers_across_segments_without_rebinding() {
    use coglet_db::ContinuityError;
    let (engine, fx, _) = mock();
    let mut service = fx.service();
    let mut db = fx.db();
    service.enqueue(fx.event(0)).unwrap();
    fx.step(&mut service, &mut db, &engine, None)
        .unwrap()
        .unwrap();
    // These markers predate this verifier: compatibility is exact verification,
    // not a migration that mints an origin from schema or owner strings.
    let observer = fx.observer();
    observer
        .execute("UPDATE _coglet_markers SET published=0", [])
        .unwrap();
    service.verify_database(&db).unwrap();
    observer
        .execute("UPDATE _coglet_markers SET published=1", [])
        .unwrap();
    let change = json!({"actor":format!("hub:{}", "3".repeat(64)),"target":C,
        "audit_id":"d".repeat(32),"ticket":null,"method":"manage.write",
        "path":"/data/continuity","before":null,"after":"31"});
    service
        .seal_boundary(&fx.setup["inputs"]["trace_id"], 20, &[change])
        .unwrap();
    service.start_segment(&json!("e".repeat(32))).unwrap();
    drop((db, service));
    let service = fx.service();
    let db = service.open_database(fx.root.path()).unwrap();
    service.verify_database(&db).unwrap();
    let (hash, catalog, revision): (String, String, Vec<u8>) = observer
        .query_row(
            "SELECT record_hash,catalog_hash,revision FROM _coglet_markers",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    for sql in [
        "UPDATE _coglet_markers SET record_hash='wrong'",
        "UPDATE _coglet_markers SET catalog_hash='wrong'",
        "UPDATE _coglet_markers SET revision=zeroblob(8)",
    ] {
        observer.execute(sql, []).unwrap();
        assert_eq!(service.verify_database(&db), Err(ContinuityError::Mismatch));
        observer
            .execute(
                "UPDATE _coglet_markers SET record_hash=?1,catalog_hash=?2,revision=?3",
                rusqlite::params![hash, catalog, revision],
            )
            .unwrap();
    }
    observer.execute("DELETE FROM _coglet_markers", []).unwrap();
    assert_eq!(service.verify_database(&db), Err(ContinuityError::Mismatch));
    assert_eq!(fx.count("_coglet_markers"), 0, "never rebind");
}
