//! A database coglet's journal entries also have exact ABI 0.2 record bytes, so
//! what the service keeps in memory must not follow them either. Measured with a
//! counting allocator, so this binary holds exactly one test.
#![cfg(feature = "native-engine")]
use coglet_db::{Catalog, Database, Grants, Pins};
use coglet_engine::{GuestMemory, StepInput};
use coglet_mock::engine::{COMPUTE_MODE, ClosureGuest, Context, MockEngine, NativeModule};
use coglet_runtime::database::{DatabaseStep, Deployment};
use coglet_runtime::{DurableStore, RuntimeService, cbor, digest};
use serde_json::{Value, json};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};

#[path = "support/database_fixture.rs"]
#[allow(dead_code)]
mod database_fixture;

struct Counting;
static LIVE: AtomicIsize = AtomicIsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(layout.size() as isize, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size() as isize, Ordering::Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        LIVE.fetch_add(
            new_size as isize - layout.size() as isize,
            Ordering::Relaxed,
        );
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const OWNER: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const WARMUP: u64 = 32;
const STEPS: u64 = 300;
/// Room for the per-record handles, far below any whole record.
const PER_STEP: isize = 512;

fn live() -> isize {
    LIVE.load(Ordering::Relaxed)
}

fn frames(mut exported: &[u8]) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    while let Some((length, rest)) = exported.split_first_chunk::<4>() {
        let (frame, rest) = rest.split_at(u32::from_be_bytes(*length) as usize);
        frames.push(frame.to_vec());
        exported = rest;
    }
    frames
}

#[test]
fn database_steps_do_not_accumulate_record_bytes_in_memory() {
    // Each step runs one read, so every record is a database record while the
    // database, outbox and effects stay the same size.
    let request = cbor(
        &json!({"operation":"statement","statement":"scan","mode":"read",
        "params":[],"max_rows":64,"max_bytes":65536}),
    )
    .unwrap();
    let code = wat::parse_str(
        r#"(module (import "coglet_v0" "db" (func (param i32 i32 i32 i32) (result i32)))
          (memory (export "memory") 3 3)
          (func (export "abi_alloc") (param i32) (result i32) i32.const 160000)
          (func (export "handle") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))"#,
    )
    .unwrap();
    let mut engine = MockEngine::default();
    engine.allow_db();
    let module = NativeModule::new(3, 3, move || {
        let request = request.clone();
        Box::new(ClosureGuest(
            move |_, _: &StepInput, cx: &mut Context<'_>| {
                cx.memory.write(1024, &request)?;
                let args = [1024, request.len() as u64, 65536, 65540];
                cx.call("coglet_v0", "db", &args)?;
                Ok(0)
            },
        ))
    });
    engine.register(code.clone(), module.unwrap()).unwrap();

    let catalog = Catalog::approve_typed(vec![database_fixture::scan()]).unwrap();
    let grants = ["db.read".to_string()];
    let manifest = json!({"version":"1.1","id":OWNER,"subscriptions":[],
        "required_capabilities":grants,"exclusive_outputs":[],
        "budgets":{"compute_mode":COMPUTE_MODE,"compute":1_000_000,"memory_pages":3,
            "host_bytes":1_000_000,"wall_time_us":30_000_000,"max_events":1},
        "database":{"schema_min":1,"schema_max":1,"catalog_hash":catalog.digest().unwrap()}});
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["manifest"] = manifest.clone();
    setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&code));
    let provenance = &mut setup["initial_files"]["/code/build/provenance.cbor"];
    let raw = hex::decode(provenance.as_str().unwrap()).unwrap();
    let mut decoded: Value = coglet_types::decode_profile(&raw)
        .unwrap()
        .deserialized()
        .unwrap();
    decoded["rewritten_sha256"] = json!(digest(&code));
    *provenance = json!(hex::encode(cbor(&decoded).unwrap()));

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut db = Database::open(&root, OWNER).unwrap();
    rusqlite::Connection::open(db.path())
        .unwrap()
        .execute_batch(
            "CREATE TABLE objects(id TEXT PRIMARY KEY NOT NULL,value TEXT NOT NULL);
             CREATE TABLE outbox (intent_id TEXT PRIMARY KEY NOT NULL, idempotency_key TEXT NOT NULL UNIQUE,
               kind TEXT NOT NULL, payload_cbor_hex TEXT NOT NULL, correlation_id TEXT NOT NULL,
               state TEXT NOT NULL CHECK (state IN ('pending','dispatching','uncertain','succeeded','failed','cancelled')),
               attempt BIGINT NOT NULL CHECK (attempt >= 0), version BIGINT NOT NULL CHECK (version > 0));
             PRAGMA user_version=1;",
        )
        .unwrap();
    let (schema_version, schema_hash) = db.schema_pin().unwrap();
    let pins = Pins {
        code_hash: digest(&code),
        schema_version,
        schema_hash,
        catalog_hash: catalog.digest().unwrap(),
        grants: Grants {
            read: true,
            write: false,
        },
        intent_kinds: Default::default(),
    };

    let wal = root.join("state.wal");
    let mut service = RuntimeService::open(&wal, &setup, 4).unwrap();
    let mut step = |service: &mut RuntimeService, n: u64| {
        let mut event = setup["inputs"]["events"][0].clone();
        event["seq"] = json!(n);
        event["correlation_id"] = json!(format!("{n:032x}"));
        service.enqueue(event).unwrap();
        let context = json!({"trace_id":setup["inputs"]["trace_id"],"logical_time":10,"seed":7,
            "budgets":manifest["budgets"],"grants":grants,"boundary":[]});
        let started = Instant::now();
        let result = service
            .run_next_database(
                &context,
                DatabaseStep {
                    engine: &engine,
                    code: &code,
                    deployment: Deployment {
                        manifest: &manifest,
                        grants: &grants,
                        pins: pins.clone(),
                    },
                    db: &mut db,
                    catalog: &catalog,
                    runtime_bytes: 8 * 1024 * 1024,
                    stack_bytes: 65536,
                    gate: None,
                },
            )
            .unwrap()
            .unwrap();
        let elapsed = started.elapsed();
        assert_eq!(result["journal"]["status"], "committed");
        let raw = hex::decode(result["record_raw"].as_str().unwrap()).unwrap();
        (raw, elapsed)
    };
    for n in 0..WARMUP {
        step(&mut service, n);
    }
    let before = live();
    let mut elapsed = Duration::ZERO;
    for n in WARMUP..WARMUP + STEPS {
        elapsed += step(&mut service, n).1;
    }
    let per_step = (live() - before) / STEPS as isize;
    println!("live heap per database step: {per_step} bytes");
    println!("mean database step: {:?}", elapsed / STEPS as u32);
    assert!(per_step < PER_STEP, "each step retained {per_step} bytes");

    // Every exact record is still exported, as committed, also after a reopen.
    let records = service.records().to_vec();
    let mut exported = Vec::new();
    service.export_journal(&mut exported).unwrap();
    let exact = frames(&exported);
    assert_eq!(exact.len() as u64, WARMUP + STEPS);
    let (last, _) = step(&mut service, WARMUP + STEPS);
    let mut appended = Vec::new();
    service.export_journal(&mut appended).unwrap();
    assert!(appended.starts_with(&exported), "exported bytes changed");
    assert_eq!(frames(&appended).last(), Some(&last));
    drop(service);

    let closed = live();
    let store = DurableStore::open(&wal).unwrap();
    let held = live() - closed;
    println!("reopened store holds {held} bytes");
    assert!(
        held < appended.len() as isize / 4,
        "reopened holds {held} of {}",
        appended.len()
    );
    let mut reopened = Vec::new();
    store.export_journal(&mut reopened).unwrap();
    assert!(reopened == appended, "reopened export differs");
    assert_eq!(store.records()[..records.len()], records);
    for (index, frame) in exact.iter().enumerate() {
        assert_eq!(
            store.database_record_bytes(index).as_deref(),
            Some(frame.as_slice())
        );
    }
}
