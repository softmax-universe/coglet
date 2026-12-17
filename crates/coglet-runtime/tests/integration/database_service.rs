//! Durable ABI 0.2 `RuntimeService` path: real WAMR and mock engines, real
//! SQLite, real WAL. Every scenario restarts through disk, never through shared
//! memory. No guest ever runs during recovery.
#![cfg(feature = "native-engine")]
use coglet_db::{
    Catalog, CellType, Database, Grants, Mode, Pins, Recovered, Statement, StepId, TypedStatement,
};
use coglet_engine::{Engine as SharedEngine, GuestMemory, StepInput};
use coglet_engine_wamr::Wamr;
use coglet_mock::engine::{ClosureGuest, Context, MockEngine, NativeModule};
use coglet_runtime::database::{DatabaseStep, Deployment, JournalGate, Publication};
use coglet_runtime::{DurableStore, RuntimeService, cbor, digest};
use coglet_types::Value as V;

use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

#[path = "../support/database_fixture.rs"]
#[allow(dead_code)]
mod database_fixture;

include!("../support/database_backup.rs");
include!("../support/database_properties.rs");
include!("../support/database_profile.rs");
include!("../support/database_continuity.rs");
include!("../support/local_factory.rs");

const C: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
type Plan = Vec<Vec<(&'static str, Vec<u8>)>>;

fn text(s: &str) -> V {
    V::Text(s.into())
}
fn field<'a>(v: &'a V, key: &str) -> &'a V {
    v.as_map()
        .unwrap()
        .iter()
        .find(|(k, _)| k.as_text() == Some(key))
        .map(|(_, v)| v)
        .unwrap()
}
fn catalog() -> Catalog {
    Catalog::approve_typed(vec![
        database_fixture::put(),
        database_fixture::scan(),
        TypedStatement {
            statement: Statement::new(
                "stale",
                "UPDATE objects SET value=?1 WHERE id=?2 AND value=?3",
                Mode::Write,
                3,
            )
            .expect_affected(1),
            parameters: vec![CellType::Text, CellType::Text, CellType::Text],
            columns: vec![],
            tables: vec!["objects".into()],
            order: vec![],
        },
        TypedStatement {
            statement: Statement::new(
                "link",
                "INSERT INTO relations(id,parent) VALUES (?1,?2)",
                Mode::Write,
                2,
            ),
            parameters: vec![CellType::Text, CellType::Text],
            columns: vec![],
            tables: vec!["relations".into(), "objects".into()],
            order: vec![],
        },
    ])
    .unwrap()
}
fn statement(name: &str) -> Vec<u8> {
    cbor(&json!({"operation":"statement","statement":name,"mode":if name == "put" {"write"} else {"read"},
        "params":if name == "put" {json!(["a","value"])} else {json!([])},"max_rows":64,"max_bytes":65536}))
    .unwrap()
}
/// Native payload: a uint64 above i64::MAX must not pass through f64/i64.
fn enqueue() -> Vec<u8> {
    let payload = V::Map(vec![
        (text("blob"), text("deadbeef")),
        (text("big"), V::Integer(u64::MAX.into())),
    ]);
    coglet_types::encode(
        "database::db-enqueue",
        &V::Map(vec![
            (text("operation"), text("enqueue")),
            (text("intent_id"), text(&"1".repeat(32))),
            (text("idempotency_key"), text(&"2".repeat(32))),
            (text("kind"), text("worker.run")),
            (text("payload"), payload),
            (text("correlation_id"), text(&"3".repeat(32))),
        ]),
    )
    .unwrap()
}
fn action() -> Vec<u8> {
    cbor(
        &json!({"coglet":C,"id":"f".repeat(32),"capability":"expression.set_expression",
        "args":{"expression":"happy","intensity":500,"duration_ms":10},"deadline":50_000_000,
        "correlation_id":"f".repeat(32)}),
    )
    .unwrap()
}
fn plan() -> Plan {
    vec![
        vec![
            ("db", statement("put")),
            ("db", enqueue()),
            ("emit", action()),
            ("db", statement("scan")),
        ],
        vec![("db", statement("scan"))],
    ]
}
fn wasm(steps: &Plan) -> Vec<u8> {
    wasm_returning(steps, "i32.const 0")
}
/// `tail` leaves handle's i32 result on the stack after every recorded call.
fn wasm_returning(steps: &Plan, tail: &str) -> Vec<u8> {
    let (mut data, mut body) = (String::new(), String::new());
    for (i, (op, raw)) in steps[0].iter().enumerate() {
        let ptr = 1024 + i * 2048;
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
    wat::parse_str(format!(
        r#"(module
      (import "coglet_v0" "db" (func $db (param i32 i32 i32 i32) (result i32)))
      (import "coglet_v0" "emit" (func $emit (param i32 i32) (result i32)))
      (memory (export "memory") 3 3) {data}
      (func (export "abi_alloc") (param i32) (result i32) i32.const 160000)
      (func (export "handle") (param i32 i32 i64 i64 i64) (result i32) {body} {tail}))"#
    ))
    .unwrap()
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
}
impl Fx {
    fn new(code: Vec<u8>, mode: &str) -> Self {
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let cat = catalog();
        let manifest = json!({"version":"1.1","id":C,"subscriptions":[],
            "required_capabilities":["db.read","db.write","expression.set_expression"],
            "exclusive_outputs":[],"budgets":{"compute_mode":mode,"compute":1_000_000,"memory_pages":3,
            "host_bytes":1_000_000,"wall_time_us":30_000_000,"max_events":1},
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
        let db = Database::open(&root.path().canonicalize().unwrap(), C).unwrap();
        let db_path = db.path().to_owned();
        let observer = rusqlite::Connection::open(&db_path).unwrap();
        observer
            .execute_batch(
                "CREATE TABLE objects(id TEXT PRIMARY KEY NOT NULL,value TEXT NOT NULL);
                 CREATE TABLE relations(id TEXT PRIMARY KEY NOT NULL,parent TEXT NOT NULL REFERENCES objects(id));
                 CREATE TABLE outbox (intent_id TEXT PRIMARY KEY NOT NULL, idempotency_key TEXT NOT NULL UNIQUE,
                   kind TEXT NOT NULL, payload_cbor_hex TEXT NOT NULL, correlation_id TEXT NOT NULL,
                   state TEXT NOT NULL CHECK (state IN ('pending','dispatching','uncertain','succeeded','failed','cancelled')),
                   attempt BIGINT NOT NULL CHECK (attempt >= 0), version BIGINT NOT NULL CHECK (version > 0));
                 PRAGMA user_version=1;",
            )
            .unwrap();
        drop((observer, db));
        Self {
            wal: root.path().join("runtime.wal"),
            root,
            db_path,
            setup,
            manifest,
            grants: [
                "db.read",
                "db.write",
                "worker.run",
                "expression.set_expression",
            ]
            .map(Into::into)
            .to_vec(),
            code,
            cat,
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
    fn event(&self, seq: u64) -> Value {
        let mut event = self.setup["inputs"]["events"][0].clone();
        event["seq"] = json!(seq);
        event["correlation_id"] = json!(format!("{seq:032x}"));
        event
    }
    fn context(&self) -> Value {
        json!({"trace_id":self.setup["inputs"]["trace_id"],"logical_time":10,"seed":7,
            "budgets":self.manifest["budgets"],"grants":["db.read","db.write","worker.run","expression.set_expression"],
            "boundary":[]})
    }
    fn step<E: SharedEngine>(
        &self,
        service: &mut RuntimeService,
        db: &mut Database,
        engine: &E,
        gate: Option<JournalGate<'_>>,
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
            intent_kinds: ["worker.run".to_string()].into(),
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
                runtime_bytes: 8 * 1024 * 1024,
                stack_bytes: 65536,
                gate,
            },
        )
    }
    fn journal(&self, service: &RuntimeService) -> Vec<Vec<u8>> {
        let mut raw = vec![];
        service.export_journal(&mut raw).unwrap();
        let mut frames = vec![];
        let mut rest = &raw[..];
        while !rest.is_empty() {
            let n = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
            frames.push(rest[4..4 + n].to_vec());
            rest = &rest[4 + n..];
        }
        frames
    }
}

fn wamr() -> (Wamr, Fx, Option<Arc<AtomicUsize>>) {
    let code = wasm(&plan());
    (
        Wamr::interpreter().allow_db(),
        Fx::new(code, coglet_engine_wamr::COMPUTE_MODE),
        None,
    )
}
fn mock() -> (MockEngine, Fx, Option<Arc<AtomicUsize>>) {
    mock_with(plan(), false)
}
/// `echo` makes handle return the low byte of the last reply length, so the
/// guest outcome depends on the bytes the host wrote into guest memory.
fn mock_with(plan: Plan, echo: bool) -> (MockEngine, Fx, Option<Arc<AtomicUsize>>) {
    let plan = Arc::new(plan);
    let code = if echo {
        wasm_returning(&plan, ECHO)
    } else {
        wasm(&plan)
    };
    let runs = Arc::new(AtomicUsize::new(0));
    let counter = runs.clone();
    let mut engine = MockEngine::default();
    engine.allow_db();
    engine
        .register(
            code.clone(),
            NativeModule::new(3, 3, move || {
                let (plan, runs) = (plan.clone(), counter.clone());
                Box::new(ClosureGuest(
                    move |_, input: &StepInput, cx: &mut Context<'_>| {
                        runs.fetch_add(1, Ordering::SeqCst);
                        for (i, (op, raw)) in plan[input.step as usize].iter().enumerate() {
                            let ptr = 1024 + i as u32 * 2048;
                            cx.memory.write(ptr, raw)?;
                            let args = if *op == "db" {
                                vec![ptr as u64, raw.len() as u64, 65536, 65540]
                            } else {
                                vec![ptr as u64, raw.len() as u64]
                            };
                            cx.call("coglet_v0", op, &args)?;
                        }
                        if echo {
                            return Ok(u32::from(cx.memory.read(65539, 1)?[0]));
                        }
                        Ok(0)
                    },
                ))
            })
            .unwrap(),
        )
        .unwrap();
    (
        engine,
        Fx::new(code, coglet_mock::engine::COMPUTE_MODE),
        Some(runs),
    )
}
fn first_step<E: SharedEngine>(fx: &Fx, engine: &E) -> (Database, RuntimeService, Value) {
    let mut db = fx.db();
    let mut service = fx.service();
    service.enqueue(fx.event(0)).unwrap();
    let result = fx
        .step(&mut service, &mut db, engine, None)
        .unwrap()
        .unwrap();
    (db, service, result)
}

fn guest_runs(runs: &Option<Arc<AtomicUsize>>) -> Option<usize> {
    runs.as_ref().map(|r| r.load(Ordering::SeqCst))
}

// Included behavior groups retain fully qualified test names and share fixtures.
include!("database_service/commit.rs");
include!("database_service/recovery.rs");
include!("database_service/admission.rs");
include!("database_service/replay.rs");

#[path = "../support/memory_database.rs"]
mod memory_database;
