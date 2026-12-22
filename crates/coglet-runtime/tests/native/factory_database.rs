//! Actual Factory guest (wasm32-wasip1, built from coglets/factory) through
//! the durable ABI 0.2 `RuntimeService`, on real WAMR and on the native mock.
//! Real SQLite, real WAL, operator-approved host migration from the actual
//! `0001.sql`, the actual Factory catalog, and offline recorded-result replay.
//! Test fixtures for operator approval / restore verification are NOT a production
//! approval or authentication boundary.
#![cfg(feature = "native-engine")]
include!("../support/factory_database.rs");
use coglet_engine::{GuestMemory, StepInput};
use coglet_mock::engine::{ClosureGuest, Context, MockEngine, NativeModule};
#[path = "../factory_dispatch_result/mod.rs"]
mod factory_dispatch_result;
#[path = "../factory_goals/mod.rs"]
mod factory_goals;
#[path = "../factory_research/mod.rs"]
mod factory_research;
#[path = "../factory_tickets/mod.rs"]
mod factory_tickets;
use factory_dispatch_result::dispatch_result_consumed;

fn field<'a>(v: &'a V, key: &str) -> &'a V {
    v.as_map()
        .unwrap()
        .iter()
        .find(|(k, _)| k.as_text() == Some(key))
        .map(|(_, v)| v)
        .unwrap()
}
/// Ordered `(op, statement-or-operation)` of every recorded guest call.
fn recorded_calls(frame: &[u8]) -> Vec<(String, String)> {
    let record = coglet_types::decode("database::db-step-record", frame).unwrap();
    field(&record, "calls")
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            let op = field(c, "op").as_text().unwrap().to_owned();
            let arg = field(c, "argument");
            let name = if op == "db" {
                let key = if field(arg, "operation").as_text() == Some("enqueue") {
                    "operation"
                } else {
                    "statement"
                };
                field(arg, key).as_text().unwrap().to_owned()
            } else {
                String::new()
            };
            (op, name)
        })
        .collect()
}

fn scenario<E: SharedEngine>(engine: E, fx: Fx) {
    let mut db = fx.db();
    let mut service = fx.service();
    service.enqueue(fx.event(0, "E1", "active")).unwrap();
    let result = fx.step(&mut service, &mut db, &engine).unwrap().unwrap();
    assert_eq!(result["journal"]["version"], "1.1");
    assert_eq!(result["journal"]["status"], "committed");
    db.dispatch_fence().unwrap();
    // Real DB effects of get/query/relations/update/append/enqueue in one commit.
    assert_eq!(fx.object("G1"), ("active".into(), 2, 20));
    assert_eq!((fx.count("events"), fx.count("outbox")), (1, 1));
    let (kind, payload): (String, String) = fx
        .observer()
        .query_row("SELECT kind,payload_cbor_hex FROM outbox", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(kind, "factory.work");
    let payload = coglet_types::decode_profile(&hex::decode(payload).unwrap()).unwrap();
    // Two peers and two relations were really read, then reported in the payload.
    assert_eq!(
        field(&payload, "peers").as_integer().map(i128::from),
        Some(2)
    );
    assert_eq!(
        field(&payload, "relations").as_integer().map(i128::from),
        Some(2)
    );
    let frames = fx.journal(&service);
    assert_eq!(frames.len(), 1);
    let calls: Vec<_> = recorded_calls(&frames[0])
        .into_iter()
        .map(|(o, n)| format!("{o}:{n}"))
        .collect();
    let expected = vec![
        "db:objects_get",
        "db:objects_query",
        "db:relations_get",
        "db:objects_update",
        "db:events_append",
        "db:enqueue",
        "log:",
    ];
    assert_eq!(calls, expected);

    // Failing step: event id collides, error propagates from handle, whole unit rolls back.
    service.enqueue(fx.event(1, "E1", "done")).unwrap();
    let failed = fx.step(&mut service, &mut db, &engine).unwrap().unwrap();
    assert_eq!(failed["journal"]["status"], "aborted");
    assert!(
        failed.to_string().contains("invalid_argument"),
        "duplicate event id must surface the host rejection"
    );
    assert_eq!(
        fx.object("G1"),
        ("active".into(), 2, 20),
        "update rolled back"
    );
    assert_eq!((fx.count("events"), fx.count("outbox")), (1, 1));
    let frames = fx.journal(&service);
    assert_eq!(frames.len(), 2);
    let aborted = coglet_types::decode("database::db-step-record", &frames[1]).unwrap();
    let rejected_call = field(&aborted, "calls").as_array().unwrap().last().unwrap();
    assert_eq!(field(rejected_call, "op").as_text(), Some("db"));
    assert_eq!(
        field(field(rejected_call, "argument"), "statement").as_text(),
        Some("events_append")
    );
    assert_eq!(
        field(field(rejected_call, "response"), "status").as_text(),
        Some("failed")
    );

    // Restart through disk; recovery has nothing to do and runs no guest.
    drop((service, db));
    let mut service = fx.service();
    let mut db = fx.db();
    assert_eq!(fx.journal(&service), frames);
    assert_eq!(
        service.recover_database(&mut db, None).unwrap(),
        Recovered::Nothing
    );
    assert!(fx.step(&mut service, &mut db, &engine).unwrap().is_none());
    // Chain continues after reopen with a fresh unique event.
    service.enqueue(fx.event(2, "E3", "done")).unwrap();
    let third = fx.step(&mut service, &mut db, &engine).unwrap().unwrap();
    assert_eq!(third["journal"]["status"], "committed");
    assert_eq!(fx.object("G1"), ("done".into(), 3, 22));
    let frames = fx.journal(&service);
    let trace_id = fx.setup["inputs"]["trace_id"].clone();
    let archive = service.export_trace(&trace_id, 23).unwrap();
    let imported = coglet_runtime::Runtime::import_trace(&archive).unwrap();
    assert_eq!(imported.export_trace(&trace_id).unwrap(), archive);
    // No guest step at this cutoff: the versioned seal and nonzero observed
    // DB revision must survive WAL reopen and an empty successor segment.
    let change = json!({"actor":format!("hub:{}","3".repeat(64)),"target":C,
        "audit_id":"d".repeat(32),"ticket":null,"method":"manage.write",
        "path":"/data/archive-cutoff","before":null,"after":"31"});
    service.seal_boundary(&trace_id, 23, &[change]).unwrap();
    drop(service);
    let mut service = RuntimeService::open(&fx.wal, &fx.setup, 8).unwrap();
    let sealed = service.export_trace(&trace_id, 23).unwrap();
    assert_eq!(sealed["trailing_boundary"]["version"], "1.1");
    assert_eq!(
        coglet_runtime::Runtime::import_trace(&sealed)
            .unwrap()
            .export_trace(&trace_id)
            .unwrap(),
        sealed
    );
    let next_id = json!("e".repeat(32));
    service.start_segment(&next_id).unwrap();
    drop(service);
    let mut service = RuntimeService::open(&fx.wal, &fx.setup, 8).unwrap();
    let empty = service.export_trace(&next_id, 23).unwrap();
    assert_eq!(empty["initial_db_revision"], third["journal"]["db_after"]);
    assert_eq!(empty["final_db_revision"], third["journal"]["db_after"]);
    assert!(empty["records"].as_array().unwrap().is_empty());
    assert_eq!(service.export_segment(&trace_id).unwrap(), sealed);
    drop((service, db));

    // Offline replay from recorded results alone: no database file exists.
    std::fs::remove_file(&fx.db_path).unwrap();
    let refs: Vec<&[u8]> = frames.iter().map(Vec::as_slice).collect();
    coglet_runtime::Runtime::from_fixture(&fx.setup)
        .unwrap()
        .replay_database(&refs, &engine, 32 * 1024 * 1024, 65536)
        .unwrap();
    assert!(!fx.db_path.exists(), "replay must not touch a database");
    assert_eq!(fx.migration.to_version, 1);
}

#[test]
fn real_wamr_runs_actual_factory_guest_end_to_end() {
    let engine = Wamr::interpreter().allow_db();
    scenario(engine, Fx::new(coglet_engine_wamr::COMPUTE_MODE));
}

/// Mock path: drives the actual Factory repository API (`transact_repository`)
/// through the mock's real `coglet_v0.db` import into the real `DatabaseHost`.
struct MockDb<'a, 'b> {
    cx: &'a mut Context<'b>,
    fatal: Option<coglet_engine::Error>,
}
impl coglet_guest_rust::Host for MockDb<'_, '_> {
    fn call(&mut self, operation: coglet_guest_rust::Operation, bytes: &[u8]) -> i32 {
        use coglet_guest_rust::Operation;
        let name = match operation {
            Operation::Timer => "timer",
            Operation::Emit => "emit",
            Operation::Llm => "llm",
            Operation::Log => "log",
        };
        let result = self
            .cx
            .memory
            .write(4096, bytes)
            .and_then(|()| self.cx.call("coglet_v0", name, &[4096, bytes.len() as u64]));
        match result {
            Ok(rc) => rc as i32,
            Err(error) => {
                self.fatal = Some(error);
                -1
            }
        }
    }
}
impl factory::DbHost for MockDb<'_, '_> {
    fn db(&mut self, request: &[u8], output: &mut [u8]) -> i32 {
        let run = (|| {
            self.cx.memory.write(4096, request)?;
            let rc = self.cx.call(
                "coglet_v0",
                "db",
                &[4096, request.len() as u64, OUT as u64, output.len() as u64],
            )?;
            use coglet_engine::GuestMemory;
            output.copy_from_slice(&self.cx.memory.read(OUT, output.len() as u32)?);
            Ok::<_, coglet_engine::Error>(rc as i32)
        })();
        match run {
            Ok(rc) => rc,
            Err(e) => {
                self.fatal = Some(e);
                -1
            }
        }
    }
}
fn mock() -> (MockEngine, Fx) {
    let (code, ..) = factory_wasm().clone();
    let mut engine = MockEngine::default();
    engine.allow_db();
    engine
        .register(
            code,
            NativeModule::new(4, 4, move || {
                Box::new(ClosureGuest(
                    move |_, input: &StepInput, cx: &mut Context<'_>| {
                        let events: Vec<coglet_guest_rust::Event> =
                            coglet_types::decode_profile(&input.events)
                                .unwrap()
                                .deserialized()
                                .unwrap();
                        let mut host = MockDb { cx, fatal: None };
                        let outcome = factory::wake(
                            &mut coglet_guest_rust::Context::new(
                                &mut host,
                                input.step,
                                input.logical_time,
                                input.seed,
                            ),
                            &events,
                        );
                        if let Some(fatal) = host.fatal.take() {
                            return Err(fatal);
                        }
                        Ok(if outcome.is_ok() { 0 } else { 1 })
                    },
                ))
            })
            .unwrap(),
        )
        .unwrap();
    (engine, Fx::new(coglet_mock::engine::COMPUTE_MODE))
}
#[test]
fn mock_runs_factory_repository_against_real_database_host() {
    let (engine, fx) = mock();
    scenario(engine, fx);
}

/// Actual guest executive: task.failed stages an LLM request and the failed
/// status survives dropping the runtime. The reply arrives as runtime.inbox,
/// which this database harness cannot yet inject; dispatch consumption is
/// proved on the host dispatcher tests.
#[test]
fn wasm_task_failed_stages_llm_and_survives_reopen() {
    let engine = Wamr::interpreter().allow_db();
    let mut fx = Fx::new(coglet_engine_wamr::COMPUTE_MODE);
    fx.grants.push("llm.complete".into());
    fx.grants.push("factory.dispatch".into());
    let policy = serde_json::to_string(&factory::executive::Policy {
        model: "mock".into(),
        remaining_budget: 9,
        available_workers: 2,
        max_priority: 100,
    })
    .unwrap();
    rusqlite::Connection::open(&fx.db_path)
        .unwrap()
        .execute(
            "INSERT INTO objects VALUES('factory-policy','policy','active',?1,1,10,10)",
            [policy],
        )
        .unwrap();
    let mut event = fx.event(0, "Efail", "active");
    event["kind"] = json!("task.failed");
    event["payload"] = json!({"task_id":"T1","trace_artifact":"sha256:trace"});
    let mut db = fx.db();
    let mut service = fx.service();
    service.enqueue(event).unwrap();
    let result = fx.step(&mut service, &mut db, &engine).unwrap().unwrap();
    assert_eq!(result["journal"]["status"], "committed");
    assert!(
        !result["journal"]["llm_requests"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    drop(service);
    drop(db);
    let _ = engine;
    assert_eq!(fx.object("T1").0, "failed");
}

/// Router authentication is supplied by the embedding fixture, as for the
/// existing migration approval fixture; this tests the actual boundary, not a
/// second direct llm.reply enqueue.
fn reply_scenario(stale: bool, duplicate: bool, dispatch: bool) {
    let engine = Wamr::interpreter().allow_db();
    let mut fx = Fx::new(coglet_engine_wamr::COMPUTE_MODE);
    fx.grants.push("llm.complete".into());
    fx.grants.push("factory.dispatch".into());
    fx.observer()
        .execute(
            "INSERT INTO objects VALUES('factory-policy','policy','active',?1,1,10,10)",
            [serde_json::to_string(&factory::executive::Policy {
                model: "mock".into(),
                remaining_budget: 9,
                available_workers: 2,
                max_priority: 100,
            })
            .unwrap()],
        )
        .unwrap();
    let mut event = fx.event(0, "Efail", "active");
    event["kind"] = json!("task.failed");
    event["payload"] = json!({"task_id":"T1","trace_artifact":"sha256:trace"});
    let mut db = fx.db();
    let mut service = fx.service();
    service.enqueue(event).unwrap();
    let first = fx.step(&mut service, &mut db, &engine).unwrap().unwrap();
    assert_eq!(first["journal"]["status"], "committed");
    let request = &first["journal"]["llm_requests"][0];
    let prompt: Value = serde_json::from_str(request["input"]["prompt"].as_str().unwrap()).unwrap();
    let proposal = json!({"state_version":prompt["state_version"],"operations":[
        {"op":"INVESTIGATE","task_id":"11111111111111111111111111111111",
        "hypothesis_id":"22222222222222222222222222222222","description":"inspect trace"},
        {"op":"DISPATCH","task_id":"11111111111111111111111111111111"}]});
    use coglet_llm::{Admission, Completion, Gateway, Provider, Route};
    use coglet_mock::llm::{MockLlm, Script};
    let routes = [(
        "mock".into(),
        Route {
            provider: "scripted".into(),
            ceiling: 2,
        },
    )]
    .into();
    let gateway_path = fx.root.path().join("gateway.sqlite");
    let mut gateway = Gateway::open(gateway_path.to_str().unwrap(), routes).unwrap();
    gateway.set_budget(C, 10).unwrap();
    gateway
        .enqueue_at(
            Admission {
                coglet: C,
                llm_complete_granted: true,
                llm_chat_granted: false,
            },
            request,
            1,
        )
        .unwrap();
    drop(gateway); // reopen the committed pending gateway call before dispatch
    let mut gateway = Gateway::open(
        gateway_path.to_str().unwrap(),
        [(
            "mock".into(),
            Route {
                provider: "scripted".into(),
                ceiling: 2,
            },
        )]
        .into(),
    )
    .unwrap();
    let mut mock = MockLlm::new([Script {
        provider: "scripted".into(),
        request: request.clone(),
        result: Ok(Completion {
            cost: 1,
            reply: json!({"request_id":request["id"],"status":"succeeded","output":{"text":proposal.to_string()}}),
        }),
    }]);
    gateway
        .dispatch_next_checked(|_| Ok(()), |call| mock.complete(call))
        .unwrap();
    assert_eq!(mock.calls.len(), 1);
    drop(gateway); // replay a durable reply without a second provider call
    let gateway = Gateway::open(
        gateway_path.to_str().unwrap(),
        [(
            "mock".into(),
            Route {
                provider: "scripted".into(),
                ceiling: 2,
            },
        )]
        .into(),
    )
    .unwrap();
    let payload = coglet_types::decode(
        "abi::llm-reply",
        &gateway.replay(C, request["id"].as_str().unwrap()).unwrap(),
    )
    .unwrap();
    if stale {
        fx.observer()
            .execute("UPDATE objects SET version=version+1 WHERE id='T1'", [])
            .unwrap();
    }
    let mut reply = fx.event(1, "reply", "active");
    reply["kind"] = json!("llm.reply");
    reply["correlation_id"] = request["correlation_id"].clone();
    reply["payload"] = payload.deserialized().unwrap();
    let message = json!({"index":0,"id":"33333333333333333333333333333333","sender":reply["source"],"event":reply});
    let after = hex::encode(format!("{}\n", message));
    drop((service, db));
    let mut service = fx.service();
    service.seal_boundary(&fx.setup["inputs"]["trace_id"], 10, &[json!({
        "actor":format!("hub:{}","a".repeat(64)),"audit_id":"44444444444444444444444444444444",
        "ticket":null,"method":"hub.inbox","target":C,"path":"/data/inbox.jsonl","before":null,"after":after
    })]).unwrap();
    let next = json!("66666666666666666666666666666666");
    service.start_segment(&next).unwrap();
    fx.setup["inputs"]["trace_id"] = next;
    drop(service);
    let mut service = fx.service();
    let mut db = fx.db();
    let replay_start = service
        .export_trace(&fx.setup["inputs"]["trace_id"], 10)
        .unwrap();
    let result = fx.step(&mut service, &mut db, &engine).unwrap().unwrap();
    assert_eq!(
        result["journal"]["status"], "committed",
        "{:?}",
        result["journal"]["failure"]
    );
    if stale {
        assert_eq!(fx.count("outbox"), 0);
        assert_eq!(
            fx.observer()
                .query_row(
                    "SELECT count(*) FROM objects WHERE type='hypothesis'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
        assert_eq!(
            fx.observer()
                .query_row(
                    "SELECT count(*) FROM events WHERE event_type='decision.stale'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            1
        );
        assert_eq!(
            result["journal"]["llm_requests"].as_array().unwrap().len(),
            1
        );
    } else {
        assert_eq!(fx.object("22222222222222222222222222222222").0, "open");
        assert_eq!(
            fx.object("11111111111111111111111111111111").0,
            "dispatched"
        );
        assert_eq!(fx.count("outbox"), 1);
        let (kind, payload): (String, String) = fx
            .observer()
            .query_row("SELECT kind,payload_cbor_hex FROM outbox", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(kind, "factory.dispatch");
        assert_eq!(
            field(
                &coglet_types::decode_profile(&hex::decode(payload).unwrap()).unwrap(),
                "task_id"
            )
            .as_text(),
            Some("11111111111111111111111111111111")
        );
    }
    if dispatch {
        drop((service, db));
        dispatch_result_consumed(&mut fx, &engine, &message, &after);
        return;
    }
    if duplicate {
        let before = fx.count("events");
        // A fresh runtime event identity naming the same immutable line cannot
        // apply the decision a second time, including after service/DB reopen.
        drop((service, db));
        service = fx.service();
        db = fx.db();
        let mut repeated = message.clone();
        repeated["index"] = json!(1);
        repeated["id"] = json!("77777777777777777777777777777777");
        let appended = format!("{}\n{}\n", message, repeated);
        let error = service.seal_boundary(&fx.setup["inputs"]["trace_id"], 10, &[json!({
            "actor":format!("hub:{}","a".repeat(64)),"audit_id":"88888888888888888888888888888888",
            "ticket":null,"method":"hub.inbox","target":C,"path":"/data/inbox.jsonl",
            "before":after,"after":hex::encode(appended)
        })]).unwrap_err();
        assert!(error.contains("pending request"), "{error}");
        assert_eq!(fx.count("events"), before);
        assert_eq!(fx.count("outbox"), 1);
    }
    let frames = fx.journal(&service);
    drop((service, db));
    // Offline guest replay from the successor segment's initial snapshot;
    // DB state and provider are not available to this execution.
    std::fs::remove_file(&fx.db_path).unwrap();
    let mut runtime = coglet_runtime::Runtime::import_trace(&replay_start).unwrap();
    let refs: Vec<&[u8]> = frames
        .iter()
        .filter(|frame| {
            let record = coglet_types::decode_profile(frame).unwrap();
            field(&record, "trace_id").as_text() == fx.setup["inputs"]["trace_id"].as_str()
        })
        .map(Vec::as_slice)
        .collect();
    assert_eq!(refs.len(), 1);
    runtime
        .replay_database(&refs, &engine, 32 * 1024 * 1024, 65536)
        .unwrap();
    assert!(!fx.db_path.exists());
}

#[test]
fn factory_wasm_llm_reply_produces_hypothesis() {
    reply_scenario(false, false, false);
}
#[test]
fn factory_wasm_stale_llm_reply_refused() {
    reply_scenario(true, false, false);
}
#[test]
fn factory_wasm_reply_survives_reopen() {
    reply_scenario(false, true, false);
}
#[test]
fn factory_wasm_reply_to_outbox_dispatch_intent() {
    reply_scenario(false, false, false);
}

#[test]
fn factory_wasm_outbox_dispatch_result_consumed() {
    reply_scenario(false, false, true);
}
