// Shared native Factory fixture; operator-approved migration is test provisioning only.
use coglet_db::{
    Catalog, CellType, CodeRange, Column, CompatibilityFloor, Database, Grants, Migration, Mode,
    OperatorApproval, Pins, Recovered, RecoveryBundle, RestoreVerifier, Statement, TypedStatement,
};
use coglet_engine::Engine as SharedEngine;
use coglet_engine_wamr::Wamr;
use coglet_runtime::database::{DatabaseStep, Deployment};
use coglet_runtime::{RuntimeService, cbor, digest};
use coglet_types::Value as V;

use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

// Factory source is compiled in-tree as a module (its nested workspace cannot be a
// dev-dependency); the Wasm guest below is built from the very same files.
#[path = "../../../../coglets/factory/src/lib.rs"]
#[allow(dead_code)]
mod factory;
#[rustfmt::skip]
use coglet_engine::nancanon;

const C: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HISTORY: &str = "CREATE TABLE IF NOT EXISTS schema_migrations(version BIGINT PRIMARY KEY NOT NULL, applied_at BIGINT NOT NULL, migration_hash TEXT NOT NULL);";
const OUT: u32 = 131072;

/// Compile the actual guest with the frozen restricted WASI inbox reader.
/// Cached for the whole test binary.
fn factory_wasm() -> &'static (Vec<u8>, u32, u32) {
    static WASM: OnceLock<(Vec<u8>, u32, u32)> = OnceLock::new();
    WASM.get_or_init(|| {
        let manifest =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../coglets/factory/Cargo.toml");
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/factory-unknown");
        let status = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
            .args([
                "build",
                "--locked",
                "--release",
                "--target",
                "wasm32-wasip1",
            ])
            .arg("--manifest-path")
            .arg(&manifest)
            .env("CARGO_TARGET_DIR", &target)
            .env(
                "RUSTFLAGS",
                // This fixture retains the guest in multiple replay snapshots. Optimize
                // its code for size so new Factory features do not exhaust the unchanged
                // materialized WAL budget just by growing the embedded artifact.
                "-C opt-level=z -C link-arg=--max-memory=16777216 -C strip=symbols",
            )
            .status()
            .unwrap();
        assert!(status.success(), "factory guest build failed");
        let code = std::fs::read(target.join("wasm32-wasip1/release/coglet_factory.wasm")).unwrap();
        let (mut imports, mut exports, mut mem) = (vec![], vec![], (0u32, 0u32));
        for payload in wasmparser::Parser::new(0).parse_all(&code) {
            match payload.unwrap() {
                wasmparser::Payload::ImportSection(reader) => {
                    for import in reader.into_imports() {
                        let import = import.unwrap();
                        imports.push((import.module.to_owned(), import.name.to_owned()));
                    }
                }
                wasmparser::Payload::ExportSection(reader) => {
                    for e in reader {
                        exports.push(e.unwrap().name.to_owned());
                    }
                }
                wasmparser::Payload::MemorySection(reader) => {
                    for m in reader {
                        let m = m.unwrap();
                        mem = (m.initial as u32, m.maximum.expect("bounded memory") as u32);
                    }
                }
                _ => {}
            }
        }
        // Engine admission validates the restricted WASI signatures and forbids
        // ambient time/random/network.
        assert!(!imports.is_empty());
        for (module, name) in &imports {
            if module == "wasi_snapshot_preview1" {
                continue;
            }
            assert_eq!(module, "coglet_v0", "unexpected import {module}.{name}");
            assert!(
                ["db", "emit", "timer", "llm", "log", "blob"].contains(&name.as_str()),
                "unexpected import {name}"
            );
        }
        assert!(imports.contains(&("coglet_v0".into(), "db".into())));
        for required in ["memory", "abi_alloc", "handle"] {
            assert!(
                exports.iter().any(|e| e == required),
                "missing export {required}"
            );
        }
        let (code, _) = nancanon::canonicalize(&code).unwrap();
        (code, mem.0, mem.1)
    })
}

/// The actual Factory catalog data, exactly as `coglets/factory/src/catalog.rs`.
fn catalog() -> Catalog {
    let kind = |s| match s {
        "text" => CellType::Text,
        "int64" => CellType::Integer,
        "nullable_text" => CellType::NullableText,
        "nullable_int64" => CellType::NullableInteger,
        _ => panic!("unknown Factory catalog type"),
    };
    Catalog::approve_typed(
        factory::catalog::STATEMENTS
            .iter()
            .map(|s| {
                let mode = if s.mode == "read" {
                    Mode::Read
                } else {
                    Mode::Write
                };
                let mut statement = Statement::new(s.id, s.sql, mode, s.parameters.len());
                if let Some(n) = s.expected_affected {
                    statement = statement.expect_affected(n);
                }
                TypedStatement {
                    statement,
                    parameters: s.parameters.iter().map(|t| kind(*t)).collect(),
                    columns: s
                        .columns
                        .iter()
                        .map(|(name, t)| Column {
                            name: (*name).into(),
                            kind: kind(*t),
                        })
                        .collect(),
                    tables: std::iter::once(s.table)
                        .chain(s.read_dependencies.iter().copied())
                        .map(str::to_string)
                        .collect(),
                    order: s.order.iter().map(|s| (*s).into()).collect(),
                }
            })
            .collect(),
    )
    .unwrap()
}

struct Approval(String);
impl OperatorApproval for Approval {
    fn verify_migration(
        &mut self,
        _: &Migration,
        digest: &str,
        proof: &[u8],
    ) -> Result<(), String> {
        if digest == self.0 && proof == b"authenticated-operator-migration-approval" {
            Ok(())
        } else {
            Err("operator approval denied".into())
        }
    }
}
struct Replay;
impl RestoreVerifier for Replay {
    fn verify_replay_and_references(
        &mut self,
        owner: &str,
        b: &RecoveryBundle,
    ) -> Result<(), String> {
        if owner == C && b.decisions.is_empty() && b.journal_head == "a".repeat(64) {
            Ok(())
        } else {
            Err("replay/head/reference verification failed".into())
        }
    }
}

/// Host-owned migration SQL: the actual `0001.sql` minus `schema_migrations`, which
/// the migration runner itself creates and records (guest never executes DDL).
fn migration_sql() -> String {
    let (head, _) = factory::SCHEMA_SQL
        .split_once("CREATE TABLE schema_migrations")
        .unwrap();
    head.trim().to_owned()
}
fn target_schema_hash() -> String {
    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let db = Database::open(&root.path().canonicalize().unwrap(), C).unwrap();
    let path = db.path().to_owned();
    drop(db);
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(&format!(
            "{}\n{HISTORY}\nPRAGMA user_version=1;",
            migration_sql()
        ))
        .unwrap();
    Database::open(&root.path().canonicalize().unwrap(), C)
        .unwrap()
        .schema_pin()
        .unwrap()
        .1
}

struct Fx {
    root: tempfile::TempDir,
    wal: PathBuf,
    db_path: PathBuf,
    setup: Value,
    manifest: Value,
    grants: Vec<String>,
    code: Vec<u8>,
    cat: Catalog,
    migration: Migration,
    now: std::cell::Cell<u64>,
}
const GRANTS: [&str; 3] = ["db.read", "db.write", "factory.work"];
impl Fx {
    fn new(mode: &str) -> Self {
        let (code, _, max_pages) = factory_wasm().clone();
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let cat = catalog();
        let manifest = json!({"version":"1.1","id":C,"subscriptions":[],
            "required_capabilities":["db.read","db.write"],
            "exclusive_outputs":[],"budgets":{"compute_mode":mode,"compute":2_000_000_000u64,
            "memory_pages":max_pages,"host_bytes":4_000_000,"wall_time_us":60_000_000,"max_events":1},
            "database":{"schema_min":1,"schema_max":1,"catalog_hash":cat.digest().unwrap()}});
        let cases: Value =
            serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
        let mut setup = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "no-effects")
            .unwrap()["steps"][0]["send"]
            .clone();
        setup["manifest"] = manifest.clone();
        setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&code));
        let raw = hex::decode(
            setup["initial_files"]["/code/build/provenance.cbor"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        let mut provenance: Value = ::coglet_types::decode_profile(&raw)
            .unwrap()
            .deserialized()
            .unwrap();
        provenance["rewritten_sha256"] = json!(digest(&code));
        setup["initial_files"]["/code/build/provenance.cbor"] =
            json!(hex::encode(cbor(&provenance).unwrap()));
        let mut db = Database::open(&root.path().canonicalize().unwrap(), C).unwrap();
        let db_path = db.path().to_owned();
        let (from_version, from_schema_hash) = db.schema_pin().unwrap();
        let range = CodeRange {
            code_hash: digest(&code),
            min: 1,
            max: 1,
        };
        let migration = Migration {
            owner: C.into(),
            from_version,
            from_schema_hash,
            to_version: 1,
            to_schema_hash: target_schema_hash(),
            sql: migration_sql(),
            compatibility: CompatibilityFloor { previous: range.clone(), current: range },
            recovery_plan: "Retain verified snapshot; stop dispatch; repair in isolation; never rewind external effects".into(),
        };
        let proof = b"authenticated-operator-migration-approval";
        db.migrate(
            &migration,
            proof,
            &mut Approval(migration.digest().unwrap()),
            &root.path().join("backup"),
            &root.path().join("trial"),
            &RecoveryBundle {
                journal_head: "a".repeat(64),
                catalog_hash: cat.digest().unwrap(),
                decisions: vec![],
                blobs: BTreeMap::new(),
            },
            &mut Replay,
        )
        .unwrap();
        assert_eq!(
            db.schema_pin().unwrap(),
            (1, migration.to_schema_hash.clone())
        );
        drop(db);
        // Host-side fixture rows (guest cannot create relations; catalog has no such statement).
        let observer = rusqlite::Connection::open(&db_path).unwrap();
        observer
            .execute_batch(
                "PRAGMA foreign_keys=ON;
            INSERT INTO objects VALUES('G1','goal','open','{}',1,10,10);
            INSERT INTO objects VALUES('T1','task','ready','{}',1,10,10);
            INSERT INTO objects VALUES('T2','task','ready','{}',1,10,10);
            INSERT INTO relations VALUES('R1','G1','T1','depends','{}',1);
            INSERT INTO relations VALUES('R2','G1','T2','depends','{}',1);",
            )
            .unwrap();
        Self {
            wal: root.path().join("runtime.wal"),
            root,
            db_path,
            setup,
            manifest,
            grants: GRANTS.map(Into::into).to_vec(),
            code,
            cat,
            migration,
            now: std::cell::Cell::new(10),
        }
    }
    fn service(&self) -> RuntimeService {
        RuntimeService::open(&self.wal, &self.setup, 4).unwrap()
    }
    fn db(&self) -> Database {
        Database::open(&self.root.path().canonicalize().unwrap(), C).unwrap()
    }
    fn observer(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(&self.db_path).unwrap()
    }
    fn count(&self, table: &str) -> i64 {
        self.observer()
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }
    fn object(&self, id: &str) -> (String, i64, i64) {
        self.observer()
            .query_row(
                "SELECT status,version,updated_at FROM objects WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
    }
    /// `factory.transact` event; `seq` also derives distinct outbox identity.
    fn event(&self, seq: u64, event_id: &str, new_status: &str) -> Value {
        let mut event = self.setup["inputs"]["events"][0].clone();
        event["seq"] = json!(seq);
        event["correlation_id"] = json!(format!("{seq:032x}"));
        event["kind"] = json!("factory.transact");
        event["payload"] = json!({"id":"G1","at":20+seq,"query_type":"task","query_status":"ready",
            "relation_type":"depends","new_status":new_status,"event_id":event_id,
            "intent_id":format!("{:032x}",seq+1),"idempotency_key":format!("{:032x}",seq+0x100),
            "kind":"factory.work","correlation_id":format!("{seq:032x}")});
        event
    }
    fn context(&self) -> Value {
        json!({"trace_id":self.setup["inputs"]["trace_id"],"logical_time":self.now.get(),"seed":7,
            "budgets":self.manifest["budgets"],"grants":self.grants,"boundary":[]})
    }
    fn step<E: SharedEngine>(
        &self,
        service: &mut RuntimeService,
        db: &mut Database,
        engine: &E,
    ) -> Result<Option<Value>, String> {
        let (schema_version, schema_hash) = db.schema_pin().unwrap();
        let pins = Pins {
            code_hash: digest(&self.code),
            schema_version,
            schema_hash,
            catalog_hash: self.cat.digest().unwrap(),
            grants: Grants {
                read: true,
                write: true,
            },
            intent_kinds: self
                .grants
                .iter()
                .filter(|g| g.starts_with("factory."))
                .cloned()
                .collect(),
        };
        service.run_next_database(
            &self.context(),
            DatabaseStep {
                engine,
                code: &self.code,
                deployment: Deployment {
                    manifest: &self.manifest,
                    grants: &self.grants,
                    pins,
                },
                db,
                catalog: &self.cat,
                runtime_bytes: 32 * 1024 * 1024,
                stack_bytes: 65536,
                gate: None,
            },
        )
    }
    fn journal(&self, service: &RuntimeService) -> Vec<Vec<u8>> {
        let mut raw = vec![];
        service.export_journal(&mut raw).unwrap();
        let (mut frames, mut rest) = (vec![], &raw[..]);
        while !rest.is_empty() {
            let n = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
            frames.push(rest[4..4 + n].to_vec());
            rest = &rest[4 + n..];
        }
        frames
    }
}