//! Run via coglets/memory/check.py with a pristine wasm32-wasip1 build.
use super::*;
#[path = "../../../../coglets/memory/database_catalog.rs"]
mod memory;

const HEAP: u32 = 32_000_000;
const STACK: u32 = 262144;

fn fixture(commands: Vec<Value>) -> (Fx, Pins) {
    let raw = std::fs::read(std::env::var("COGLET_MEMORY_DB_WASM").unwrap()).unwrap();
    let (code, _) = coglet_engine::nancanon::canonicalize(&raw).unwrap();
    let mut fx = Fx::new(code, coglet_engine_wamr::COMPUTE_MODE);
    fx.observer()
        .execute_batch(&format!(
            "DROP TABLE relations; DROP TABLE objects; {}",
            memory::schema()
        ))
        .unwrap();
    fx.cat = memory::catalog().unwrap();
    fx.manifest["database"]["catalog_hash"] = json!(fx.cat.digest().unwrap());
    fx.grants = vec!["db.read".into(), "db.write".into()];
    fx.manifest["required_capabilities"] = json!(fx.grants);
    fx.manifest["budgets"]["compute"] = json!(2_000_000_000);
    fx.manifest["budgets"]["memory_pages"] = json!(256);
    fx.manifest["budgets"]["host_bytes"] = json!(16_000_000);
    fx.manifest["budgets"]["max_events"] = json!(4);
    fx.setup["manifest"] = fx.manifest.clone();
    fx.setup["initial_files"]["/code/memory/coworld.json"] =
        json!(hex::encode(br#"{"coworld":"arena"}"#));
    let mut inbox = Vec::new();
    fx.setup["initial_inbox_wakes"] = json!((0..commands.len()).collect::<Vec<_>>());
    for (n, command) in commands.into_iter().enumerate() {
        let id = format!("{n:032x}");
        let event = json!({"source":C,"seq":n,"logical_time":n,"kind":"memory.command","payload":command,"correlation_id":id});
        let row = json!({"index":n,"id":id,"sender":C,"event":event});
        let line = serde_json::to_vec(&row).unwrap();
        assert!(line.len() <= 65536);
        inbox.extend(line);
        inbox.push(b'\n');
    }
    fx.setup["initial_files"]["/data/inbox.jsonl"] = json!(hex::encode(inbox));
    let (schema_version, schema_hash) = fx.db().schema_pin().unwrap();
    let pins = Pins {
        code_hash: digest(&fx.code),
        schema_version,
        schema_hash,
        catalog_hash: fx.cat.digest().unwrap(),
        grants: Grants {
            read: true,
            write: true,
        },
        intent_kinds: Default::default(),
    };
    (fx, pins)
}
fn open(fx: &Fx) -> RuntimeService {
    RuntimeService::open(&fx.wal, &fx.setup, 64).unwrap()
}
fn step(fx: &Fx, pins: &Pins, service: &mut RuntimeService, db: &mut Database) -> Value {
    batch(fx, pins, service, db, 1).remove(0)
}
fn batch(
    fx: &Fx,
    pins: &Pins,
    service: &mut RuntimeService,
    db: &mut Database,
    count: usize,
) -> Vec<Value> {
    let mut context = fx.context();
    context["budgets"]["max_events"] = json!(count);
    context["grants"] = json!(fx.grants);
    let result = service
        .run_next_database(
            &context,
            DatabaseStep {
                engine: &Wamr::interpreter().allow_db(),
                code: &fx.code,
                deployment: Deployment {
                    manifest: &fx.manifest,
                    grants: &fx.grants,
                    pins: pins.clone(),
                },
                db,
                catalog: &fx.cat,
                runtime_bytes: HEAP,
                stack_bytes: STACK,
                gate: None,
            },
        )
        .unwrap()
        .unwrap();
    let record = &result["journal"];
    assert_eq!(
        record["status"],
        "committed",
        "failure {:?}, usage {:?}, calls {:?}",
        record["failure"],
        record["usage"],
        record["calls"].as_array().map(Vec::len)
    );
    let calls = record["calls"].as_array().unwrap();
    assert!(!calls.is_empty() && calls.len() <= 32);
    assert!(
        calls
            .iter()
            .all(|call| call["response"]["next_cursor"].is_null())
    );
    let raw = page(fx, "core/0000000000000000");
    let state: Value = serde_json::from_str(&raw).unwrap();
    let replies = state["replies"].as_array().unwrap();
    assert_eq!(replies.len(), count);
    replies.clone()
}
fn page(fx: &Fx, id: &str) -> String {
    fx.observer()
        .query_row("SELECT * FROM objects WHERE id=?1", [id], |row| {
            let mut raw = String::new();
            for i in 1..16 {
                raw.push_str(&row.get::<_, String>(i)?);
            }
            Ok(raw)
        })
        .unwrap()
}
fn write(rev: usize, body: Value) -> Value {
    json!({"method":"memory.write","coworld":"arena","expected_revision":rev,"write":body})
}
fn query(body: Value) -> Value {
    json!({"method":"memory.query","coworld":"arena","query":body})
}
fn point(x: usize) -> Value {
    json!({"x":x,"y":0,"z":0})
}
fn scoped(rev: usize, start: usize, count: usize) -> Value {
    let voxels = (start..start + count)
        .map(|x| json!({"at":point(x),"block":"stone"}))
        .collect::<Vec<_>>();
    write(
        rev,
        json!({"kind":"scoped_world","scope_id":"build","voxels":voxels}),
    )
}
fn world(rev: usize, offset: usize) -> Value {
    query(json!({"kind":"world","revision":rev,"offset":offset,"limit":2}))
}
#[test]
#[ignore = "needs COGLET_MEMORY_DB_WASM from coglets/memory/check.py"]
fn memory_sqlite_restart_and_replay() {
    let (fx, pins) = fixture(vec![scoped(0, 0, 3), scoped(0, 4, 1), world(1, 1)]);
    let mut service = open(&fx);
    let mut db = fx.db();
    let limits = coglet_engine::Limits {
        compute_mode: coglet_engine_wamr::COMPUTE_MODE.into(),
        compute: 2_000_000_000,
        memory_pages: 256,
        host_bytes: 16_000_000,
        runtime_bytes: HEAP,
        stack_bytes: STACK,
        deadline: std::time::Instant::now() + std::time::Duration::from_secs(30),
    };
    assert!(Wamr::interpreter().load(&fx.code, &limits).is_err());
    for wrong_grant in [true, false] {
        let mut pins = pins.clone();
        if wrong_grant {
            pins.grants.write = false;
        } else {
            pins.catalog_hash = "0".repeat(64);
        }
        let rejected = coglet_runtime::database::admit(
            &Wamr::interpreter().allow_db(),
            &fx.code,
            Deployment {
                manifest: &fx.manifest,
                grants: &fx.grants,
                pins,
            },
            &mut db,
            &fx.cat,
            limits.clone(),
        );
        assert!(rejected.is_err());
    }
    assert_eq!(fx.count("objects"), 0);
    assert_eq!(
        step(&fx, &pins, &mut service, &mut db)["value"]["revision"],
        1
    );
    drop((service, db));
    let mut service = open(&fx);
    let mut db = fx.db();
    assert_eq!(
        step(&fx, &pins, &mut service, &mut db)["error"],
        "command_refused"
    );
    let reply = step(&fx, &pins, &mut service, &mut db);
    assert_eq!(reply["value"]["records"][1]["value"]["at"], point(2));
    let frames = fx.journal(&service);
    let mut replay = coglet_runtime::Runtime::from_fixture(&fx.setup).unwrap();
    assert_eq!(
        replay
            .replay_database(
                &frames.iter().map(Vec::as_slice).collect::<Vec<_>>(),
                &Wamr::interpreter().allow_db(),
                HEAP,
                STACK
            )
            .unwrap()
            .len(),
        3
    );
}

#[test]
#[ignore = "needs COGLET_MEMORY_DB_WASM from coglets/memory/check.py"]
fn memory_sqlite_large_provenance_and_undo() {
    const BATCHES: usize = 40;
    let mut commands = Vec::new();
    for n in 0..BATCHES {
        let materials = (0..8)
            .map(|i| json!({"item":format!("{i}{}","x".repeat(120)),"count":i+1}))
            .collect::<Vec<_>>();
        let owner = format!("builder{:03}", n / 5);
        let regions = (0..44)
            .map(|i| {
                let at = point(1000 * n + 4 * i);
                json!({"owner":owner,"bounds":{"min":at,"max":at},"materials":materials})
            })
            .collect::<Vec<_>>();
        commands.push(write(
            n,
            json!({"kind":"record_ownership","regions":regions}),
        ));
    }
    // Either invalid command would touch every ownership page if preparation
    // ran before checking the delta count and individual material counts.
    let wide = |i: usize| {
        json!({"owner":format!("builder{:03}", i % (BATCHES / 5)),
               "bounds":{"min":point(0),"max":point(100_000)},"materials":[]})
    };
    let too_many = (0..65).map(wide).collect::<Vec<_>>();
    let mut invalid = (0..BATCHES / 5).map(wide).collect::<Vec<_>>();
    invalid[0]["materials"] = json!([{"item":"stone","count":0}]);
    for regions in [too_many, invalid] {
        commands.push(write(
            BATCHES,
            json!({"kind":"record_ownership","regions":regions}),
        ));
    }
    // The last page contains a known block before the build. The other
    // cells are unknown, so undo must remove them and restore only this one.
    let original = json!({"at":point(2399),"block":"clay"});
    commands.push(write(
        BATCHES,
        json!({"kind":"scoped_world","scope_id":"old","voxels":[original]}),
    ));
    for i in 0..3 {
        commands.push(scoped(BATCHES + 1 + i, 800 * i, 800));
    }
    let rev = BATCHES + 4;
    commands.extend([
        query(json!({"kind":"owner_summary","bounds":{"min":point(19000),"max":point(19200)}})),
        world(rev, 0),
        world(rev, 2398),
        query(json!({"kind":"undo_snapshot","scope_id":"build"})),
        write(rev, json!({"kind":"undo","scope_id":"build"})),
        world(rev + 1, 0),
    ]);
    let (fx, pins) = fixture(commands);
    let mut service = open(&fx);
    let mut db = fx.db();
    // Multiple commands per commit also exercise the provisional in-wake state.
    for n in (0..BATCHES).step_by(4) {
        for (i, reply) in batch(&fx, &pins, &mut service, &mut db, 4)
            .iter()
            .enumerate()
        {
            assert_eq!(reply["value"]["revision"], n + i + 1, "{reply}");
        }
    }
    let ownership = || {
        let index = page(&fx, "index/0000000000000000");
        let directory: Value = serde_json::from_str(&index).unwrap();
        let pages = directory["regions"]
            .as_object()
            .unwrap()
            .keys()
            .map(|id| page(&fx, id))
            .collect::<Vec<_>>();
        (index, pages)
    };
    let before = ownership();
    assert!(before.1.len() > 32);
    for n in BATCHES..BATCHES + 2 {
        let reply = step(&fx, &pins, &mut service, &mut db);
        assert_eq!(reply["inbox_id"], format!("{n:032x}"));
        assert_eq!(reply["error"], "command_refused");
        assert_eq!(reply["revision"], BATCHES);
        assert!(ownership() == before);
    }
    // The next row must still commit against the unchanged revision.
    for n in BATCHES..rev {
        let reply = step(&fx, &pins, &mut service, &mut db);
        assert_eq!(reply["value"]["revision"], n + 1, "{reply}");
    }
    drop((service, db));
    let mut service = open(&fx);
    let mut db = fx.db();
    let directory: Value = serde_json::from_str(&page(&fx, "index/0000000000000000")).unwrap();
    let bytes: usize = directory["regions"]
        .as_object()
        .unwrap()
        .keys()
        .map(|id| page(&fx, id).len())
        .sum();
    assert!(bytes > 1024 * 1024);
    let undo: String = (0..directory["undo"].as_u64().unwrap())
        .map(|i| page(&fx, &format!("undo/{i:016x}")))
        .collect();
    assert_eq!(
        serde_json::from_str::<Value>(&undo).unwrap()[0]["cells"]
            .as_array()
            .unwrap()
            .len(),
        2400
    );
    let summary = step(&fx, &pins, &mut service, &mut db);
    let value = &summary["value"];
    assert_eq!(value["regions"][0]["owner"], "builder003");
    assert_eq!(
        value["regions"].as_array().unwrap().len() as u64 + value["omitted"].as_u64().unwrap(),
        44
    );
    assert_eq!(
        step(&fx, &pins, &mut service, &mut db)["value"]["next_offset"],
        2
    );
    let last = step(&fx, &pins, &mut service, &mut db);
    assert_eq!(last["value"]["records"][1]["value"]["at"], point(2399));
    assert_eq!(last["value"]["records"][1]["value"]["block"], "stone");
    assert_eq!(last["value"]["next_offset"], Value::Null);
    assert_eq!(
        step(&fx, &pins, &mut service, &mut db)["error"],
        "reply_too_large"
    );
    assert_eq!(
        step(&fx, &pins, &mut service, &mut db)["value"]["revision"],
        rev + 1
    );
    assert_eq!(
        step(&fx, &pins, &mut service, &mut db)["value"]["records"],
        json!([{"kind":"voxel","value":original}])
    );
}
