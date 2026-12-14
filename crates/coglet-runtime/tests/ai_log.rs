use coglet_runtime::{MockEngine, Runtime};
use coglet_runtime::trace::{
    Limits, Query, Store,
    ai_log::{AiLogQuery, MAX_PATTERN_BYTES, MAX_ROWS},
};
use serde_json::{Value, json};

const PRIVATE: &str = "PRIVATE_prompt_reply_key_bill_url";
fn setup() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut send = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "llm")
        .unwrap()["steps"][0]["send"]
        .clone();
    send["guest_script"]["calls"][0]["argument"]["input"] = json!({"prompt":PRIVATE,
        "why":PRIVATE,"plan":PRIVATE,"tools":[PRIVATE],"latency_ms":19,"spend":42});
    send["initial_files"]["/data/private"] = json!(hex::encode(PRIVATE));
    send
}
fn recording(steps: u64, reply: bool) -> (Value, Value) {
    let send = setup();
    let mut runtime = Runtime::from_fixture(&send).unwrap();
    let mut previous = Value::Null;
    for step in 0..steps {
        let mut input = send["inputs"].clone();
        input["step"] = json!(step);
        input["logical_time"] = json!(10 + step);
        input["previous"] = previous;
        input["events"][0]["seq"] = json!(step);
        let mut script = send["guest_script"].clone();
        script["calls"][0]["argument"]["id"] = json!(format!("{step:032x}"));
        // Multiple attempts in one step, including rejected calls, must not collapse.
        let mut denied = script["calls"][0].clone();
        denied["result"] = json!(4);
        script["calls"].as_array_mut().unwrap().push(denied);
        let output = runtime.step(&input, &mut MockEngine::new(script)).unwrap();
        previous = output["journal"]["record_hash"].clone();
    }
    if reply {
        let actor = format!("hub:{}", "3".repeat(64));
        let message = json!({"index":0,"id":"8".repeat(32),"sender":actor,
            "event":{"kind":"llm.reply","source":actor,"seq":0,"logical_time":100,
                "correlation_id":"4".repeat(32),"payload":{"request_id":format!("{:032x}",0),
                    "status":"succeeded","output":{"text":PRIVATE,"plan":PRIVATE,"tools":[PRIVATE],"spend":42}}}});
        let mut line = serde_json::to_vec(&message).unwrap();
        line.push(b'\n');
        runtime
            .seal_boundary(
                &send["inputs"]["trace_id"],
                100,
                &[json!({"actor":actor,
            "audit_id":"8".repeat(32),"ticket":null,"method":"hub.inbox",
            "target":send["manifest"]["id"],"path":"/data/inbox.jsonl","before":null,
            "after":hex::encode(line)})],
            )
            .unwrap();
    }
    (
        runtime.export_trace(&send["inputs"]["trace_id"]).unwrap(),
        send,
    )
}
fn ingest(store: &mut Store, trace: &Value) -> String {
    store
        .ingest("run", 10, &serde_json::to_vec(trace).unwrap())
        .unwrap()
}
fn read(store: &Store, id: &str, q: AiLogQuery<'_>) -> Value {
    let result = store.read_ai_log(id, q).unwrap();
    assert!(!result.to_string().contains(PRIVATE));
    assert!(!result.to_string().contains(&hex::encode(PRIVATE)));
    result
}

#[test]
fn recorded_live_and_imported_replay_are_equal_with_truthful_references() {
    let (trace, send) = recording(3, true);
    // Independent guest re-execution, then importer round-trip; no live provider.
    let mut replay = Runtime::from_fixture(&send).unwrap();
    // Scripts vary per step, so use the first fixed-script recording separately
    // below for independent replay, while import validates this multi-call trace.
    let mut single = Runtime::from_fixture(&send).unwrap();
    single
        .step(
            &send["inputs"],
            &mut MockEngine::new(send["guest_script"].clone()),
        )
        .unwrap();
    let one = single.export_trace(&send["inputs"]["trace_id"]).unwrap();
    replay
        .replay(
            one["records"].as_array().unwrap(),
            &mut MockEngine::new(send["guest_script"].clone()),
        )
        .unwrap();
    // replay verifies on a clone and deliberately does not mutate its receiver.
    replay
        .step(
            &send["inputs"],
            &mut MockEngine::new(send["guest_script"].clone()),
        )
        .unwrap();
    assert_eq!(replay.export_trace(&one["trace_id"]).unwrap(), one);
    let imported = Runtime::import_trace(&trace)
        .unwrap()
        .export_trace(&trace["trace_id"])
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path().join("trace.db"), Limits::default()).unwrap();
    let id = ingest(&mut store, &trace);
    let other = ingest(&mut store, &imported);
    let rows = read(&store, &id, AiLogQuery::default());
    assert_eq!(rows, read(&store, &other, AiLogQuery::default()));
    assert_eq!(rows["rows"].as_array().unwrap().len(), 6);
    assert_eq!(
        rows["rows"][0]["reply_ref"],
        json!({"path":"/data/inbox.jsonl","index":0})
    );
    assert!(
        rows["rows"][1]["reply_ref"].is_null(),
        "rejected duplicate is not a completed request"
    );
    assert!(
        rows["rows"][2]["reply_ref"].is_null(),
        "pending request has no reply"
    );
    for row in rows["rows"].as_array().unwrap() {
        let pointer = row["request_ref"].as_str().unwrap();
        assert_eq!(trace.pointer(pointer).unwrap()["op"], "llm");
        for field in [
            "reason",
            "why",
            "plan_ref",
            "repair_refs",
            "tool_refs",
            "latency_ms",
            "spend",
        ] {
            assert!(
                row[field].is_null(),
                "{field} is not a typed retained field"
            );
        }
    }
    let one_id = ingest(&mut store, &one);
    let replay_id = ingest(&mut store, &replay.export_trace(&one["trace_id"]).unwrap());
    assert_eq!(
        read(&store, &one_id, AiLogQuery::default()),
        read(&store, &replay_id, AiLogQuery::default())
    );
}

#[test]
fn exclusive_sequence_pagination_is_stable_and_literal_filters_do_not_probe_payloads() {
    let (trace, _) = recording(7, false);
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path().join("trace.db"), Limits::default()).unwrap();
    let id = ingest(&mut store, &trace);
    let all = read(&store, &id, AiLogQuery::default());
    let mut after = None;
    let mut gathered = Vec::new();
    loop {
        let q = AiLogQuery {
            after,
            limit: 3,
            ..Default::default()
        };
        let page = read(&store, &id, q.clone());
        assert_eq!(page, read(&store, &id, q));
        gathered.extend(page["rows"].as_array().unwrap().clone());
        after = page["next_after"].as_u64();
        if after.is_none() {
            break;
        }
    }
    assert_eq!(json!(gathered), all["rows"]);
    assert_eq!(
        gathered
            .iter()
            .map(|r| r["sequence"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        (1..=14).collect::<Vec<_>>()
    );
    for pattern in [PRIVATE, ".*", "(?s).*", "LLM", "missing"] {
        assert_eq!(
            read(
                &store,
                &id,
                AiLogQuery {
                    pattern: Some(pattern),
                    ..Default::default()
                }
            )["rows"],
            json!([])
        );
    }
    assert_eq!(
        read(
            &store,
            &id,
            AiLogQuery {
                pattern: Some("llm"),
                ..Default::default()
            }
        ),
        all
    );
    assert_eq!(
        read(
            &store,
            &id,
            AiLogQuery {
                after: Some(14),
                ..Default::default()
            }
        )["rows"],
        json!([])
    );
    assert_eq!(
        read(
            &store,
            &id,
            AiLogQuery {
                after: Some(u64::MAX),
                ..Default::default()
            }
        )["rows"],
        json!([])
    );
    assert_eq!(
        read(
            &store,
            &id,
            AiLogQuery {
                after: Some(0),
                ..Default::default()
            }
        ),
        all
    );
}

#[test]
fn namespace_selection_is_explicit_and_store_limits_and_authorization_are_unchanged() {
    let (trace, _) = recording(1, false);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trace.db");
    let mut store = Store::open(
        &path,
        Limits {
            query_rows: 2,
            ..Default::default()
        },
    )
    .unwrap();
    let id = ingest(&mut store, &trace);
    let coglet = trace["coglet"].as_str().unwrap();
    let entries = store
        .query(Query {
            coglet: Some(coglet),
            run: Some("run"),
            since: 10,
            until: 10,
            limit: 1,
        })
        .unwrap();
    assert_eq!(entries[0].id, id);
    let q = AiLogQuery {
        coglet: Some(coglet),
        limit: 2,
        ..Default::default()
    };
    assert_eq!(
        read(&store, &id, q.clone())["rows"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        read(
            &store,
            &id,
            AiLogQuery {
                coglet: Some("coglet:other"),
                ..q.clone()
            }
        )["rows"],
        json!([])
    );
    // Possession of ID/filter is not a grant: this trusted local API, like fetch,
    // requires its embedding caller to authorize the complete private archive.
    assert!(
        String::from_utf8(store.fetch(&id).unwrap())
            .unwrap()
            .contains(PRIVATE)
    );
    assert!(!read(&store, &id, q).to_string().contains(PRIVATE));
    assert!(
        store
            .read_ai_log(
                &id,
                AiLogQuery {
                    limit: 3,
                    ..Default::default()
                }
            )
            .is_err()
    );
    drop(store);
    assert!(
        Store::open(&path, Limits::default()).is_err(),
        "persisted policy still authoritative"
    );
}

#[test]
fn empty_invalid_oversized_and_corrupt_inputs_fail_closed_without_private_diagnostics() {
    let (empty, _) = recording(0, false);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trace.db");
    let mut store = Store::open(&path, Limits::default()).unwrap();
    let id = ingest(&mut store, &empty);
    assert_eq!(read(&store, &id, AiLogQuery::default())["rows"], json!([]));
    for q in [
        AiLogQuery {
            limit: 0,
            ..Default::default()
        },
        AiLogQuery {
            limit: MAX_ROWS + 1,
            ..Default::default()
        },
        AiLogQuery {
            limit: usize::MAX,
            ..Default::default()
        },
        AiLogQuery {
            pattern: Some(""),
            ..Default::default()
        },
        AiLogQuery {
            coglet: Some(""),
            ..Default::default()
        },
    ] {
        assert!(store.read_ai_log(&id, q).is_err());
    }
    for len in [MAX_PATTERN_BYTES, MAX_PATTERN_BYTES + 1] {
        let pattern = "x".repeat(len);
        assert_eq!(
            store
                .read_ai_log(
                    &id,
                    AiLogQuery {
                        pattern: Some(&pattern),
                        ..Default::default()
                    }
                )
                .is_ok(),
            len == MAX_PATTERN_BYTES
        );
    }
    let name = "c".repeat(129);
    assert!(
        store
            .read_ai_log(
                &id,
                AiLogQuery {
                    coglet: Some(&name),
                    ..Default::default()
                }
            )
            .is_err()
    );
    for bad in ["", "../archive", &"F".repeat(64), &"f".repeat(64)] {
        let error = store
            .read_ai_log(bad, AiLogQuery::default())
            .unwrap_err()
            .to_string();
        assert_eq!(error, "invalid or unavailable AI log archive");
    }
    assert!(
        store
            .ingest("r", 0, format!("{{\"{PRIVATE}\":").as_bytes())
            .is_err()
    );
    assert!(
        store
            .ingest("r", 0, &vec![b' '; Limits::default().archive_bytes + 1])
            .is_err()
    );
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute(
        "UPDATE archives SET body=?1 WHERE id=?2",
        rusqlite::params![PRIVATE.as_bytes(), id],
    )
    .unwrap();
    // Even a mismatched coglet/after filter does not bypass whole-archive validation.
    let error = store
        .read_ai_log(
            &id,
            AiLogQuery {
                coglet: Some("other"),
                after: Some(u64::MAX),
                ..Default::default()
            },
        )
        .unwrap_err()
        .to_string();
    assert_eq!(error, "invalid or unavailable AI log archive");
    assert!(!error.contains(PRIVATE));
}
