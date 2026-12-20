//! Independent original-WAL oracle for the native router2 lifecycle/step cases.
//!
//! The expectation is produced by `generate_router2_native_cases.py --expected`
//! from the qualified coglet-counter bytes (never from a wire reply). The reader
//! parses the retired ORIGINAL framed-CBOR bytes: no production recovery, no repair,
//! no writable handle. Journal records, the ordered `/logs` stream, runtime files,
//! lifecycle receipts, recovery authority and receiver ledger/audit must all match.
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;
type Error = Box<dyn std::error::Error + Send + Sync>;

#[derive(Clone)]
pub struct Frame {
    pub state: Value,
    pub journal: Value,
    pub log_stream: Option<String>,
}

pub fn verify(wal: &Path, expected: &Value) -> Result<(), Error> {
    let raw = std::fs::read(wal)?;
    let frames = read_frames(&raw)?;
    check(&frames, expected)?;
    // Corruption controls on the ACTUAL native WAL projection, never the source file.
    for field in ["device", "methods", "expires", "purpose"] {
        let mut mutant = frames.clone();
        mutant.last_mut().ok_or("empty WAL")?.state["managed"]["recovery"]["delegation"]["statement"]
            [field] = json!("corrupt");
        if check(&mutant, expected).is_ok() {
            return Err(format!("actual delegation corruption accepted: {field}").into());
        }
    }
    if expected["steps"].as_u64().unwrap_or(0) > 0 {
        let mut mutant = frames.clone();
        mutant.last_mut().ok_or("empty WAL")?.state["runtime"]["files"]["/data/count"] =
            json!("33");
        if check(&mutant, expected).is_ok() {
            return Err("actual count corruption accepted".into());
        }
        let mut mutant = frames.clone();
        let at = mutant
            .iter()
            .position(|f| !f.journal.is_null())
            .ok_or("missing record")?;
        mutant[at].journal["record_hash"] = json!("ff".repeat(32));
        if check(&mutant, expected).is_ok() {
            return Err("actual journal hash corruption accepted".into());
        }
    }
    if std::fs::read(wal)? != raw {
        return Err("oracle changed original WAL".into());
    }
    Ok(())
}

/// Strict reader: checksum, previous-hash chain, no partial/empty/trailing bytes.
pub fn read_frames(mut raw: &[u8]) -> Result<Vec<Frame>, Error> {
    let mut previous = Value::Null;
    let mut frames = Vec::new();
    while !raw.is_empty() {
        if raw.len() < 4 {
            return Err("partial WAL header".into());
        }
        let n = u32::from_be_bytes(raw[..4].try_into()?) as usize;
        raw = &raw[4..];
        if n == 0 || n > raw.len() {
            return Err("partial/empty WAL transaction".into());
        }
        let decoded = coglet_types::decode_profile(&raw[..n])?;
        raw = &raw[n..];
        let coglet_types::Value::Map(mut entries) = decoded else {
            return Err("WAL is not a map".into());
        };
        let at = entries
            .iter()
            .position(|(k, _)| k.as_text() == Some("hash"))
            .ok_or("missing WAL checksum")?;
        let hash = entries.remove(at).1;
        let expected_hash = hex::encode(Sha256::digest(coglet_types::encode_profile(
            &coglet_types::Value::Map(entries.clone()),
        )?));
        if hash.as_text() != Some(expected_hash.as_str()) {
            return Err("WAL checksum mismatch".into());
        }
        let transaction: Value = coglet_types::Value::Map(entries).deserialized()?;
        if transaction["previous"] != previous {
            return Err("WAL chain mismatch".into());
        }
        if transaction.get("db_record").is_some() {
            return Err("database frame in native router case".into());
        }
        previous = json!(expected_hash);
        frames.push(Frame {
            state: transaction.get("state").ok_or("missing WAL state")?.clone(),
            journal: transaction.get("journal").cloned().unwrap_or(Value::Null),
            log_stream: transaction
                .get("log_stream")
                .map(|v| v.as_str().map(str::to_owned).ok_or("log_stream text"))
                .transpose()?,
        });
    }
    if frames.is_empty() {
        return Err("empty WAL".into());
    }
    Ok(frames)
}

/// Denial frames carry only the closed bounded error object, never private bytes.
pub fn check_error(reply: &Value) -> Result<(), Error> {
    if reply["type"] != "error" {
        return Ok(());
    }
    let code = reply["error"]["code"].as_str().ok_or("error code")?;
    if !matches!(code, "conflict" | "not_found" | "permission_denied") {
        return Err("unexpected native lifecycle error code".into());
    }
    let expected = json!({"type":"error","correlation_id":reply["correlation_id"],
        "error":{"code":code,"message":code,"retryable":false}});
    if reply != &expected {
        return Err(format!("non-canonical or disclosing error: {reply}").into());
    }
    Ok(())
}

fn object<'a>(value: &'a Value, what: &str) -> Result<&'a Map<String, Value>, Error> {
    value
        .as_object()
        .ok_or_else(|| format!("{what} is not an object").into())
}

fn same(got: &Value, want: &Value, what: &str) -> Result<(), Error> {
    if got == want {
        Ok(())
    } else {
        Err(format!("{what} differs: got {got} expected {want}").into())
    }
}

pub fn check(frames: &[Frame], expected: &Value) -> Result<(), Error> {
    let state = &frames.last().ok_or("empty WAL")?.state;
    let steps = expected["steps"].as_u64().ok_or("expected steps")? as usize;
    // Lifecycle custody (hub.start / hub.stop receipts and retained authority).
    let managed = &state["managed"];
    let want = &expected["managed"];
    same(&managed["running"], &want["running"], "managed.running")?;
    same(&managed["paused"], &want["paused"], "managed.paused")?;
    same(
        &managed["cancellation_pending"],
        &json!(false),
        "cancellation_pending",
    )?;
    same(&managed["recovery_fault"], &Value::Null, "recovery_fault")?;
    let operations = object(&managed["operations"], "managed.operations")?;
    let wanted = object(&want["operations"], "expected managed operations")?;
    if operations.keys().ne(wanted.keys()) {
        return Err(format!(
            "lifecycle ledger differs: {:?} vs {:?}",
            operations.keys().collect::<Vec<_>>(),
            wanted.keys().collect::<Vec<_>>()
        )
        .into());
    }
    for (id, w) in wanted {
        let got = &operations[id];
        same(&got["intent"], &w["intent"], "lifecycle intent")?;
        same(&got["receipt"], &w["receipt"], "lifecycle receipt")?;
        same(&got["scope"], &w["scope"], "lifecycle scope")?;
    }
    let recovery = &managed["recovery"];
    if want["recovery"].is_null() {
        same(recovery, &Value::Null, "recovery")?;
    } else {
        let w = &want["recovery"];
        for key in [
            "operation_id",
            "intent",
            "scope",
            "grant_generation",
            "delegation_generation",
        ] {
            same(&recovery[key], &w[key], key)?;
        }
        same(
            &recovery["delegation"],
            &expected["delegation"],
            "complete provisioned recovery delegation",
        )?;
    }
    // Quiescent committed runtime: exact files, step counter and no leaked work.
    let runtime = &state["runtime"];
    same(&runtime["files"], &expected["files"], "runtime files")?;
    same(&runtime["step"], &json!(steps), "runtime step")?;
    same(
        &runtime["next_source_seq"],
        &json!(steps),
        "next source seq",
    )?;
    same(
        &runtime["unresolved_attempt"],
        &Value::Null,
        "unresolved attempt",
    )?;
    same(
        &runtime["trace_id"],
        &if steps > 0 {
            expected["schedule"]["trace_id"].clone()
        } else {
            Value::Null
        },
        "trace id",
    )?;
    if !state["staged_boundary"].is_null() || state["router"]["queue"] != json!([]) {
        return Err("staged boundary or router queue leaked".into());
    }
    if state["dispatches"] != json!({}) || state["dispatch_order"] != json!([]) {
        return Err("dispatch side ledger is not empty".into());
    }
    same(&state["receiver"], &expected["receiver"], "receiver ledger")?;
    check_journal(frames, expected, steps)
}

fn check_journal(frames: &[Frame], expected: &Value, steps: usize) -> Result<(), Error> {
    let wanted = expected["records"].as_array().ok_or("expected records")?;
    if wanted.len() != steps {
        return Err("expectation step count mismatch".into());
    }
    let mut stream = String::new();
    let mut seen = 0usize;
    let mut previous_hash = Value::Null;
    let mut previous_time = 0u64;
    for frame in frames {
        if let Some(text) = &frame.log_stream {
            stream.push_str(text);
        }
        if frame.journal.is_null() {
            if frame.log_stream.is_some() {
                return Err("log stream without a journal record".into());
            }
            continue;
        }
        let want = wanted.get(seen).ok_or("unexpected extra journal record")?;
        let rec = &frame.journal;
        let keys = [
            "version",
            "trace_id",
            "coglet",
            "step",
            "logical_time",
            "seed",
            "previous",
            "code_hash",
            "manifest_hash",
            "before_hash",
            "input_hash",
            "output_hash",
            "engine",
            "budgets",
            "grants",
            "events",
            "boundary",
            "calls",
            "actions",
            "timers",
            "llm_requests",
            "logs",
            "input_files",
            "output_files",
            "usage",
            "status",
            "record_hash",
        ];
        let object = object(rec, "journal")?;
        if object.len() != keys.len() || keys.iter().any(|k| !object.contains_key(*k)) {
            return Err("journal is not the closed committed 1.0 shape".into());
        }
        for (field, key) in [
            ("version", "version"),
            ("trace_id", "trace_id"),
            ("coglet", "coglet"),
            ("step", "step"),
            ("seed", "seed"),
            ("code_hash", "code_hash"),
            ("manifest_hash", "manifest_hash"),
            ("before_hash", "before_hash"),
            ("input_hash", "input_hash"),
            ("output_hash", "output_hash"),
            ("budgets", "budgets"),
            ("grants", "grants"),
            ("boundary", "boundary"),
            ("logs", "logs"),
            ("calls", "calls"),
            ("actions", "actions"),
            ("timers", "timers"),
            ("llm_requests", "llm_requests"),
            ("input_files", "input_files"),
            ("output_files", "output_files"),
            ("status", "status"),
        ] {
            same(&rec[field], &want[key], &format!("journal {seen} {field}"))?;
        }
        same(
            &rec["engine"]["policy"],
            &want["policy"],
            "journal engine policy",
        )?;
        if rec["engine"]["build"].as_str().is_none_or(str::is_empty) {
            return Err("journal lacks native engine build identity".into());
        }
        if !rec["failure"].is_null() {
            return Err("committed journal carries a failure".into());
        }
        // Exactly one synthetic wake; only its runtime-measured clock is free.
        let events = rec["events"].as_array().ok_or("journal events")?;
        let [event] = events.as_slice() else {
            return Err("journal does not contain exactly one event".into());
        };
        let time = event["logical_time"].as_u64().ok_or("event logical_time")?;
        let mut event_without_time = event.clone();
        event_without_time
            .as_object_mut()
            .ok_or("event object")?
            .remove("logical_time");
        same(&event_without_time, &want["event"], "journal wake event")?;
        same(&rec["logical_time"], &json!(time), "record/event clock")?;
        // First supervised sample establishes the epoch at runtime time zero.
        // Later samples may not move backward (clock.rs::supervised_at).
        if time < previous_time {
            return Err("logical clock moved backward".into());
        }
        previous_time = time;
        same(&rec["previous"], &previous_hash, "journal chain")?;
        let mut unhashed = rec.clone();
        unhashed
            .as_object_mut()
            .ok_or("journal object")?
            .remove("record_hash");
        let calculated = hex::encode(Sha256::digest(coglet_proto::wire::encode(&unhashed)?));
        same(
            &rec["record_hash"],
            &json!(calculated),
            "journal record hash",
        )?;
        previous_hash = rec["record_hash"].clone();
        for (used, budget) in [
            ("compute", "compute"),
            ("memory_pages", "memory_pages"),
            ("wall_time_us", "wall_time_us"),
            ("host_bytes", "host_bytes"),
        ] {
            let used = rec["usage"][used].as_u64().ok_or("usage field")?;
            let budget = want["budgets"][budget].as_u64().ok_or("budget field")?;
            if used > budget {
                return Err("native usage is over budget".into());
            }
        }
        if rec["usage"]["compute"].as_u64() == Some(0) {
            return Err("native guest consumed no compute: the engine did not run it".into());
        }
        // Atomic publication: the same frame carries the state after this step.
        same(
            &frame.state["runtime"]["files"],
            &want["output_files"],
            "frame files",
        )?;
        same(
            &frame.state["runtime"]["step"],
            &json!(seen + 1),
            "frame step",
        )?;
        seen += 1;
    }
    if seen != steps {
        return Err(format!("journal has {seen} committed steps, expected {steps}").into());
    }
    if stream
        != expected["log_stream"]
            .as_str()
            .ok_or("expected log stream")?
    {
        return Err(format!("ordered /logs stream differs: {stream:?}").into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// Python expectation for a case over a minimal stand-in module. The oracle
    /// logic is wasm-independent; the Python code never inspects the bytes.
    fn expected(case: &str) -> Value {
        let dir = tempfile::tempdir().unwrap();
        let wasm = dir.path().join("stand-in.wasm");
        std::fs::write(&wasm, b"\0asm\x01\0\0\0").unwrap();
        let tool = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../coglet-runtime/tools/generate_router2_native_cases.py");
        let out = Command::new("python3")
            .arg(tool)
            .args(["--expected", case, "--wasm"])
            .arg(&wasm)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let mut value: Value = serde_json::from_slice(&out.stdout).unwrap();
        let key = iroh::SecretKey::from_bytes(&[3; 32]);
        let device = iroh::SecretKey::from_bytes(&[5; 32]).public();
        let statement = json!({"purpose":"delegation","hub":value["hub"],"device":device.to_string(),
            "coglet":value["target"],"generation":9,"expires":1_800_001_000u64,"methods":value["lifecycle_methods"]});
        value["delegation"] = json!({"signer":key.public().to_string(),
            "signature":hex::encode(key.sign(&coglet_proto::signing::preimage("delegation",&statement).unwrap()).to_bytes()),"statement":statement});
        value
    }

    /// WAL-shaped frames derived from an expectation (the generator's own maps).
    fn frames_of(want: &Value) -> Vec<Frame> {
        let mut frames = Vec::new();
        let base = want["install_files"].clone();
        let mut previous = Value::Null;
        for (k, record) in want["records"].as_array().unwrap().iter().enumerate() {
            let mut journal = json!({"version":record["version"],"trace_id":record["trace_id"],
                "coglet":record["coglet"],"step":k,"logical_time":1000 + k,"seed":record["seed"],
                "previous":previous,"code_hash":record["code_hash"],"manifest_hash":record["manifest_hash"],
                "before_hash":record["before_hash"],"output_hash":record["output_hash"],
                "engine":{"build":"wamr","policy":record["policy"]},"budgets":record["budgets"],
                "grants":record["grants"],"events":[],"boundary":[],"logs":record["logs"],
                "calls":record["calls"],"actions":[],"timers":[],"llm_requests":[],"input_hash":record["input_hash"],
                "input_files":record["input_files"],"output_files":record["output_files"],
                "usage":{"compute":7,"memory_pages":1,"wall_time_us":10,"host_bytes":4},"status":"committed","record_hash":format!("{k:064x}")});
            let mut event = record["event"].clone();
            event["logical_time"] = json!(1000 + k);
            journal["events"] = json!([event]);
            journal.as_object_mut().unwrap().remove("record_hash");
            journal["record_hash"] = json!(hex::encode(Sha256::digest(
                coglet_proto::wire::encode(&journal).unwrap()
            )));
            previous = journal["record_hash"].clone();
            let step_files = record["output_files"].clone();
            let line = want["log_stream"]
                .as_str()
                .unwrap()
                .lines()
                .nth(k)
                .map(|l| format!("{l}\n"));
            frames.push(Frame {
                state: json!({"runtime":{"files":step_files,"step":k + 1}}),
                journal,
                log_stream: line,
            });
        }
        let mut state = json!({
            "managed": {"running":want["managed"]["running"],"paused":want["managed"]["paused"],
                "cancellation_pending":false,"recovery_fault":null,
                "operations":{},"recovery":want["managed"]["recovery"]},
            "runtime": {"files":want["files"],"step":want["steps"],"next_source_seq":want["steps"],
                "unresolved_attempt":null,"trace_id":if want["steps"] == 0 { Value::Null } else { want["schedule"]["trace_id"].clone() }},
            "staged_boundary":null,"router":{"queue":[]},"dispatches":{},"dispatch_order":[],
            "receiver": want["receiver"]});
        for (id, op) in want["managed"]["operations"].as_object().unwrap() {
            state["managed"]["operations"][id.as_str()] = json!({
                "intent":op["intent"],"receipt":op["receipt"],"scope":op["scope"]});
        }
        if !state["managed"]["recovery"].is_null() {
            state["managed"]["recovery"]["delegation"] = want["delegation"].clone();
        }
        let _ = base;
        frames.push(Frame {
            state,
            journal: Value::Null,
            log_stream: None,
        });
        frames
    }

    #[test]
    fn accepts_each_independently_expected_native_case() {
        for case in [
            "native-pause-single-step",
            "native-single-step-requires-pause",
            "native-lifecycle-start-stop",
            "native-alias-pause-step-canonical-retry",
        ] {
            let want = expected(case);
            check(&frames_of(&want), &want).unwrap_or_else(|e| panic!("{case}: {e}"));
        }
    }

    #[test]
    fn alias_oracle_requires_canonical_custody_and_one_native_step() {
        let want = expected("native-alias-pause-step-canonical-retry");
        let good = frames_of(&want);
        check(&good, &want).unwrap();
        for (id, canonical, alias) in [
            ("12".repeat(16), "manage.pause", "debug.pause"),
            ("13".repeat(16), "manage.step", "debug.step"),
        ] {
            for field in ["request", "scope"] {
                let mut bad = frames_of(&want);
                bad.last_mut().unwrap().state["receiver"]["operations"][&id][field]["method"] =
                    json!(alias);
                assert!(check(&bad, &want).is_err(), "retained {alias} in {field}");
            }
            let mut bad = frames_of(&want);
            for row in bad.last_mut().unwrap().state["receiver"]["audit"]
                .as_array_mut()
                .unwrap()
            {
                if row["method"] == canonical {
                    row["method"] = json!(alias);
                }
            }
            assert!(check(&bad, &want).is_err(), "retained {alias} audit");
        }
        let mut duplicate = frames_of(&want);
        duplicate.insert(
            1,
            Frame {
                state: good[0].state.clone(),
                journal: good[0].journal.clone(),
                log_stream: good[0].log_stream.clone(),
            },
        );
        assert!(
            check(&duplicate, &want).is_err(),
            "duplicate native step accepted"
        );
    }

    #[test]
    fn pause_step_oracle_requires_real_counter_state_and_receipts() {
        let want = expected("native-pause-single-step");
        let good = frames_of(&want);
        assert_eq!(good.len(), 3);
        let mutants: Vec<(&str, Box<dyn Fn(&mut Vec<Frame>)>)> = vec![
            (
                "count file",
                Box::new(|f| {
                    let last = f.last_mut().unwrap();
                    last.state["runtime"]["files"]["/data/count"] = json!("33");
                }),
            ),
            (
                "missing step record",
                Box::new(|f| {
                    f.remove(1);
                }),
            ),
            (
                "extra step record",
                Box::new(|f| {
                    let extra = Frame {
                        state: f[1].state.clone(),
                        journal: f[1].journal.clone(),
                        log_stream: f[1].log_stream.clone(),
                    };
                    f.insert(2, extra);
                }),
            ),
            (
                "log stream",
                Box::new(|f| f[0].log_stream = Some("{}\n".into())),
            ),
            (
                "journal step",
                Box::new(|f| f[1].journal["step"] = json!(5)),
            ),
            (
                "journal event",
                Box::new(|f| f[1].journal["events"][0]["kind"] = json!("sensor.tick")),
            ),
            (
                "event correlation",
                Box::new(|f| f[0].journal["events"][0]["correlation_id"] = json!("aa".repeat(16))),
            ),
            (
                "code hash",
                Box::new(|f| f[0].journal["code_hash"] = json!("00".repeat(32))),
            ),
            ("seed", Box::new(|f| f[1].journal["seed"] = json!(1))),
            (
                "failure",
                Box::new(|f| f[0].journal["failure"] = json!({"kind":"trap"})),
            ),
            (
                "clock",
                Box::new(|f| f[1].journal["events"][0]["logical_time"] = json!(1000)),
            ),
            (
                "chain",
                Box::new(|f| f[1].journal["previous"] = json!("bad")),
            ),
            (
                "zero compute",
                Box::new(|f| f[0].journal["usage"]["compute"] = json!(0)),
            ),
            (
                "over budget",
                Box::new(|f| f[0].journal["usage"]["host_bytes"] = json!(u64::MAX)),
            ),
            (
                "host call leaked",
                Box::new(|f| f[1].journal["calls"] = json!([{"op":"emit"}])),
            ),
            (
                "input hash",
                Box::new(|f| f[1].journal["input_hash"] = json!("00".repeat(32))),
            ),
            (
                "receipt state",
                Box::new(|f| {
                    let ops = f[2].state["receiver"]["operations"]
                        .as_object_mut()
                        .unwrap();
                    let id = ops.keys().last().unwrap().clone();
                    ops[&id]["receipt"]["state"] = json!("queued");
                }),
            ),
            (
                "receipt step",
                Box::new(|f| {
                    let ops = f[2].state["receiver"]["operations"]
                        .as_object_mut()
                        .unwrap();
                    let id = ops.keys().last().unwrap().clone();
                    ops[&id]["receipt"]["step"] = json!(0);
                }),
            ),
            (
                "completed trace",
                Box::new(|f| {
                    let ops = f[2].state["receiver"]["operations"]
                        .as_object_mut()
                        .unwrap();
                    let id = ops.keys().last().unwrap().clone();
                    ops[&id]["completed_trace"] = json!("00".repeat(16));
                }),
            ),
            (
                "audit",
                Box::new(|f| {
                    f[2].state["receiver"]["audit"][3]["after_hash"] = json!("00".repeat(32))
                }),
            ),
            (
                "audit missing",
                Box::new(|f| {
                    f[2].state["receiver"]["audit"]
                        .as_array_mut()
                        .unwrap()
                        .pop();
                }),
            ),
            (
                "pending",
                Box::new(|f| f[2].state["receiver"]["pending"] = json!(["leak"])),
            ),
            (
                "active step",
                Box::new(|f| f[2].state["receiver"]["active_step"] = json!("leak")),
            ),
            (
                "not paused",
                Box::new(|f| f[2].state["managed"]["paused"] = json!(false)),
            ),
            (
                "start receipt",
                Box::new(|f| {
                    let ops = f[2].state["managed"]["operations"].as_object_mut().unwrap();
                    let id = ops.keys().next().unwrap().clone();
                    ops[&id]["receipt"]["state"] = json!("failed");
                }),
            ),
            (
                "start intent",
                Box::new(|f| {
                    let ops = f[2].state["managed"]["operations"].as_object_mut().unwrap();
                    let id = ops.keys().next().unwrap().clone();
                    ops[&id]["intent"] = json!("00".repeat(32));
                }),
            ),
            (
                "recovery authority",
                Box::new(|f| f[2].state["managed"]["recovery"]["delegation_generation"] = json!(1)),
            ),
            (
                "unresolved attempt",
                Box::new(|f| f[2].state["runtime"]["unresolved_attempt"] = json!({"x":1})),
            ),
            (
                "staged boundary",
                Box::new(|f| f[2].state["staged_boundary"] = json!({"changes":[]})),
            ),
            (
                "router wake",
                Box::new(|f| f[2].state["router"]["queue"] = json!([[1, {}]])),
            ),
        ];
        check(&good, &want).unwrap();
        for (name, mutate) in &mutants {
            let mut frames = frames_of(&want);
            mutate(&mut frames);
            assert!(check(&frames, &want).is_err(), "mutant {name} accepted");
        }
    }

    #[test]
    fn single_step_guard_and_lifecycle_expectations_reject_leaked_effects() {
        let guard = expected("native-single-step-requires-pause");
        assert_eq!(guard["steps"], 1);
        assert_eq!(guard["conflicts"].as_array().unwrap().len(), 1);
        let conflict = guard["conflicts"][0].as_str().unwrap().to_owned();
        // A rejected step that leaked a ledger row, a second journal step or a pre-pause
        // count file must each differ from the independently expected state.
        let mut leaked = frames_of(&guard);
        let last = leaked.last_mut().unwrap();
        let row = last.state["receiver"]["operations"]
            .as_object()
            .unwrap()
            .values()
            .next()
            .unwrap()
            .clone();
        last.state["receiver"]["operations"][conflict.as_str()] = row;
        assert!(check(&leaked, &guard).is_err());
        let lifecycle = expected("native-lifecycle-start-stop");
        assert_eq!(lifecycle["steps"], 0);
        for mutate in [
            (|s: &mut Value| s["managed"]["running"] = json!(true)) as fn(&mut Value),
            |s| s["runtime"]["step"] = json!(1),
            |s| s["managed"]["operations"] = json!({}),
            |s| s["managed"]["recovery"] = Value::Null,
            |s| s["runtime"]["files"]["/data/count"] = json!("31"),
        ] {
            let mut frames = frames_of(&lifecycle);
            mutate(&mut frames.last_mut().unwrap().state);
            assert!(check(&frames, &lifecycle).is_err());
        }
    }

    #[test]
    fn strict_reader_refuses_partial_corrupt_and_reordered_wal_without_repair() {
        let dir = tempfile::tempdir().unwrap();
        let wal = dir.path().join("evidence.wal");
        {
            let mut store = coglet_runtime::DurableStore::open(&wal).unwrap();
            store.commit(&json!({"n":1}), None).unwrap();
            store.commit(&json!({"n":2}), None).unwrap();
        }
        let raw = std::fs::read(&wal).unwrap();
        assert_eq!(read_frames(&raw).unwrap().len(), 2);
        let split = 4 + u32::from_be_bytes(raw[..4].try_into().unwrap()) as usize;
        for mutant in [
            [raw.as_slice(), &[0]].concat(),
            raw[..raw.len() - 1].to_vec(),
            [&raw[split..], &raw[..split]].concat(),
            {
                let mut bytes = raw.clone();
                *bytes.last_mut().unwrap() ^= 1;
                bytes
            },
        ] {
            std::fs::write(&wal, &mutant).unwrap();
            assert!(verify(&wal, &json!({})).is_err());
            assert_eq!(
                std::fs::read(&wal).unwrap(),
                mutant,
                "oracle repaired evidence"
            );
        }
    }

    #[test]
    fn rejects_forged_inner_hash_and_complete_delegation_mutants() {
        let want = expected("native-pause-single-step");
        for field in ["device", "methods", "expires", "purpose"] {
            let mut frames = frames_of(&want);
            frames.last_mut().unwrap().state["managed"]["recovery"]["delegation"]["statement"]
                [field] = json!("wrong");
            assert!(check(&frames, &want).is_err(), "delegation {field}");
        }
        for field in ["signature", "signer"] {
            let mut frames = frames_of(&want);
            frames.last_mut().unwrap().state["managed"]["recovery"]["delegation"][field] =
                json!("00".repeat(64));
            assert!(check(&frames, &want).is_err(), "delegation {field}");
        }
        let mut frames = frames_of(&want);
        frames[0].journal["record_hash"] = json!("ff".repeat(32));
        frames[1].journal["previous"] = json!("ff".repeat(32));
        assert!(
            check(&frames, &want).is_err(),
            "forged chained inner hashes"
        );
        let mut frames = frames_of(&want);
        frames[0].journal["extra"] = json!("secret");
        assert!(check(&frames, &want).is_err(), "unknown journal field");
    }

    #[test]
    fn error_frames_must_be_the_closed_bounded_object() {
        let good = json!({"type":"error","correlation_id":"01".repeat(16),
            "error":{"code":"conflict","message":"conflict","retryable":false}});
        check_error(&good).unwrap();
        let mut leak = good.clone();
        leak["error"]["message"] = json!("private bytes");
        assert!(check_error(&leak).is_err());
        let mut extra = good;
        extra["result"] = json!({"text":"1"});
        assert!(check_error(&extra).is_err());
    }
}
