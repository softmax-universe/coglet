//! Real Wasm -> existing DatabaseStep/Unit::complete/WalJournal path, synthetic DB only.
use super::*;
use crate::database::{DatabaseStep, Deployment};
use coglet_db::{
    Catalog, CellType, Column, Database, Grants, Mode, Pins, Statement, TypedStatement,
};
use coglet_engine_wamr::Wamr;

fn database_catalog() -> Catalog {
    Catalog::approve_typed(vec![
        TypedStatement {
            statement: Statement::new(
                "put",
                "INSERT INTO objects(id,value) VALUES (?1,?2)",
                Mode::Write,
                2,
            ),
            parameters: vec![CellType::Text, CellType::Text],
            columns: vec![],
            tables: vec!["objects".into()],
            order: vec![],
        },
        TypedStatement {
            statement: Statement::new(
                "scan",
                "SELECT id,value FROM objects ORDER BY id",
                Mode::Read,
                0,
            ),
            parameters: vec![],
            columns: ["id", "value"]
                .into_iter()
                .map(|name| Column {
                    name: name.into(),
                    kind: CellType::Text,
                })
                .collect(),
            tables: vec!["objects".into()],
            order: vec!["id".into()],
        },
    ])
    .unwrap()
}

fn importer() -> Vec<u8> {
    let request = cbor(&json!({"operation":"statement","statement":"put","mode":"write","params":["!!!!!","!!!!!"],"max_rows":64,"max_bytes":65536})).unwrap();
    let placeholders: Vec<_> = request
        .windows(5)
        .enumerate()
        .filter_map(|(i, w)| (w == b"!!!!!").then_some(i + 1024))
        .collect();
    let (id_placeholder, placeholder) = (placeholders[0], placeholders[1]);
    let data = request
        .iter()
        .map(|b| format!("\\{b:02x}"))
        .collect::<String>();
    let key = u64::from_le_bytes(*b"\x65value\x65\0");
    // The guest copies the actual admitted event's five-byte value, not a
    // fixture constant, into its typed DB statement. A missing input traps.
    wat::parse_str(format!(r#"(module
      (import "coglet_v0" "db" (func $db (param i32 i32 i32 i32) (result i32)))
      (memory (export "memory") 3 3)
      (data (i32.const 1024) "{data}")
      (func (export "abi_alloc") (param i32) (result i32) i32.const 160000)
      (func (export "handle") (param $p i32) (param $n i32) (param i64 i64 i64) (result i32)
        (local $i i32)
        local.get $p local.set $i
        block $found loop $scan
          local.get $i local.get $p local.get $n i32.add i32.const 8 i32.sub i32.gt_u if unreachable end
          local.get $i i64.load i64.const 72057594037927935 i64.and i64.const {key} i64.eq br_if $found
          local.get $i i32.const 1 i32.add local.set $i br $scan
        end end
        i32.const {id_placeholder} local.get $i i32.const 7 i32.add i32.const 5 memory.copy
        i32.const {placeholder} local.get $i i32.const 7 i32.add i32.const 5 memory.copy
        i32.const 1024 i32.const {} i32.const 65536 i32.const 65540 call $db if unreachable end
        i32.const 0))"#, request.len())).unwrap()
}

#[test]
fn private_store_native_database_admission_readback_and_wal_provenance() {
    for (index, ns) in STORES.into_iter().enumerate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("runtime.wal");
        let cat = database_catalog();
        let code = importer();
        let mut s = setup(ns);
        s["manifest"]["version"] = json!("1.1");
        s["manifest"]["required_capabilities"] = json!(["db.read", "db.write"]);
        s["manifest"]["budgets"] = json!({"compute_mode":coglet_engine_wamr::COMPUTE_MODE,"compute":1_000_000,"memory_pages":3,"host_bytes":1_000_000,"wall_time_us":30_000_000,"max_events":1});
        s["manifest"]["database"] =
            json!({"schema_min":1,"schema_max":1,"catalog_hash":cat.digest().unwrap()});
        s["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&code));
        let raw = hex::decode(
            s["initial_files"]["/code/build/provenance.cbor"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        let mut build: Value = coglet_types::decode_profile(&raw)
            .unwrap()
            .deserialized()
            .unwrap();
        build["rewritten_sha256"] = json!(digest(&code));
        s["initial_files"]["/code/build/provenance.cbor"] =
            json!(hex::encode(cbor(&build).unwrap()));
        let mut db = Database::open(dir.path(), OWNER).unwrap();
        let observer = rusqlite::Connection::open(db.path()).unwrap();
        observer.execute_batch("CREATE TABLE objects(id TEXT PRIMARY KEY NOT NULL,value TEXT NOT NULL); PRAGMA user_version=1;").unwrap();
        let service = open(&path, &s, ns, true);
        provision(&service, ns);
        let mut session = link(service.clone(), ns, 900);
        let values = [
            "mail1", "heal2", "loca3", "pers4", "inte5", "snap6", "peop7", "bind8", "forg9",
            "mes10", "sen11", "rec12", "cur13",
        ];
        assert_eq!(values.len(), STORES.len());
        let mut input = event(ns, 1);
        input["payload"]["value"] = json!(values[index]);
        assert_eq!(send(&mut session, &input), 0);
        let mut guard = service.lock().unwrap();
        let (schema_version, schema_hash) = db.schema_pin().unwrap();
        let pins = Pins {
            code_hash: digest(&code),
            schema_version,
            schema_hash,
            catalog_hash: cat.digest().unwrap(),
            grants: Grants {
                read: true,
                write: true,
            },
            intent_kinds: Default::default(),
        };
        let manifest = s["manifest"].clone();
        let grants = vec!["db.read".to_owned(), "db.write".to_owned()];
        let mut context = s["inputs"].clone();
        context["budgets"] = manifest["budgets"].clone();
        context["grants"] = json!(grants);
        context["boundary"] = json!([]);
        let result = guard
            .run_next_database(
                &context,
                DatabaseStep {
                    engine: &Wamr::interpreter().allow_db(),
                    code: &code,
                    deployment: Deployment {
                        manifest: &manifest,
                        grants: &grants,
                        pins,
                    },
                    db: &mut db,
                    catalog: &cat,
                    runtime_bytes: 8 * 1024 * 1024,
                    stack_bytes: 65536,
                    gate: None,
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(result["journal"]["status"], "committed", "{result}");
        assert!(result["journal"]["usage"]["compute"].as_u64().unwrap() > 0);
        assert_eq!(
            observer
                .query_row(
                    "SELECT value FROM objects WHERE id=?1",
                    [values[index]],
                    |r| r.get::<_, String>(0)
                )
                .unwrap(),
            values[index]
        );
        let step = result["journal"]["step"].as_u64().unwrap();
        let prov = &guard.state.private_step_provenance[&step];
        assert!(!prov.tainted);
        assert_eq!(prov.sources.len(), 1);
        assert_eq!(prov.sources[0].kind, ns);
        assert_eq!(prov.sources[0].ownership_epoch, 1);
        assert_eq!(prov.sources[0].source, SOURCE);
        assert_eq!(prov.sources[0].owner, OWNER);
        assert!(RuntimeService::record_has_private_content(
            &result["journal"]
        ));
        guard.private_bind_actor(SOURCE, 1, "alice").unwrap();
        guard
            .receiver_read_for("alice", &format!("@step/{step}"), 0, 65536)
            .unwrap();
        assert_eq!(
            guard
                .receiver_read_for("bob", &format!("@step/{step}"), 0, 65536)
                .unwrap_err(),
            "permission_denied"
        );
        // A subsequent ordinary input executes the SAME real guest and inserts
        // a distinct row. The committed step must still carry the original
        // private dependency; a public input cannot declassify shared state.
        guard.enqueue(json!({"source":"hub:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
            "kind":"sensor.tick","seq":1,"logical_time":2000,"payload":{"value":"publi"},
            "correlation_id":"5".repeat(32)})).unwrap();
        context["trace_id"] = guard.state.runtime.trace_id.clone().unwrap();
        let later = guard
            .run_next_database(
                &context,
                DatabaseStep {
                    engine: &Wamr::interpreter().allow_db(),
                    code: &code,
                    deployment: Deployment {
                        manifest: &manifest,
                        grants: &grants,
                        pins: Pins {
                            code_hash: digest(&code),
                            schema_version,
                            schema_hash: db.schema_pin().unwrap().1,
                            catalog_hash: cat.digest().unwrap(),
                            grants: Grants {
                                read: true,
                                write: true,
                            },
                            intent_kinds: Default::default(),
                        },
                    },
                    db: &mut db,
                    catalog: &cat,
                    runtime_bytes: 8 * 1024 * 1024,
                    stack_bytes: 65536,
                    gate: None,
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(later["journal"]["status"], "committed", "{later}");
        assert!(later["journal"]["usage"]["compute"].as_u64().unwrap() > 0);
        let later_step = later["journal"]["step"].as_u64().unwrap();
        assert_eq!(
            guard.state.private_step_provenance[&later_step].sources,
            guard.state.private_step_provenance[&step].sources
        );
        assert_eq!(
            guard
                .receiver_read_for("bob", &format!("@step/{later_step}"), 0, 65536)
                .unwrap_err(),
            "permission_denied"
        );
        assert_eq!(
            observer
                .query_row("SELECT count(*) FROM objects", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            2
        );
        let original_records = guard.store.records().len();
        drop(guard);
        drop(session);
        drop(service);
        drop(db);
        drop(observer);
        let reopened = open(&path, &s, ns, true);
        let mut db = Database::open(dir.path(), OWNER).unwrap();
        let mut guard = reopened.lock().unwrap();
        guard.recover_database(&mut db, None).unwrap();
        let observer = rusqlite::Connection::open(db.path()).unwrap();
        assert_eq!(
            observer
                .query_row("SELECT count(*) FROM objects", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            2
        );
        assert_eq!(
            guard.state.private_step_provenance[&later_step].sources,
            guard.state.private_step_provenance[&step].sources
        );
        assert_eq!(
            guard.state.private_step_provenance[&step].sources[0].source,
            SOURCE
        );
        assert_eq!(
            guard.state.private_step_provenance[&step].sources[0].owner,
            OWNER
        );
        assert_eq!(
            guard.state.private_step_provenance[&step].sources[0].ownership_epoch,
            1
        );
        assert_eq!(
            guard.store.records().len(),
            original_records,
            "no guest reexecution on recovery"
        );
        guard
            .receiver_read_for("alice", &format!("@step/{step}"), 0, 65536)
            .unwrap();
        assert_eq!(
            guard
                .receiver_read_for("bob", &format!("@step/{step}"), 0, 65536)
                .unwrap_err(),
            "permission_denied"
        );
    }
}
