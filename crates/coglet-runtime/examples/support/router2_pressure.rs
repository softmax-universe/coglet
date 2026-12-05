//! Real native queue pressure; no handler-direct admissions or synthetic engine.
//! All retained expectations originate in the neutral Python input generator.
use crate::{Error, oracle, unary};
use coglet_proto::wire;
use coglet_runtime::RuntimeService;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{io::AsyncWriteExt, task::JoinHandle};

fn same(got: &Value, want: &Value, what: &str) -> Result<(), Error> {
    if got == want {
        Ok(())
    } else {
        Err(format!("pressure {what} differs: got {got} expected {want}").into())
    }
}

// Capture complete original bytes under the writer's existing mutex, but never
// call production recovery or hold the service lock during parsing/QUIC waits.
fn snapshot(shared: &Arc<Mutex<RuntimeService>>, wal: &Path) -> Result<Vec<u8>, Error> {
    let _guard = shared.lock().map_err(|_| "poisoned pressure service")?;
    Ok(std::fs::read(wal)?)
}
fn active(
    shared: &Arc<Mutex<RuntimeService>>,
    hold: &JoinHandle<Result<Value, Error>>,
) -> Result<(), Error> {
    if hold.is_finished()
        || !shared
            .lock()
            .map_err(|_| "poisoned pressure service")?
            .has_unresolved_attempt()
    {
        return Err("pressure lost its actual native unresolved-attempt fence".into());
    }
    Ok(())
}

pub async fn run(
    connection: &iroh::endpoint::Connection,
    shared: &Arc<Mutex<RuntimeService>>,
    wal: &Path,
    expected: &Value,
    steps: &[Value],
    hold: JoinHandle<Result<Value, Error>>,
) -> Result<(), Error> {
    let admissions = expected["pressure"]["admissions"]
        .as_array()
        .ok_or("pressure admissions")?;
    if admissions.len() != 255 {
        return Err("not 255 actual admission inputs".into());
    }
    for (i, row) in admissions.iter().enumerate() {
        active(shared, &hold)?;
        let reply = unary(connection, row["request"].clone()).await?;
        same(
            &reply,
            &json!({"type":"reply","correlation_id":row["request"]["correlation_id"],"result":row["saved"]["receipt"]}),
            "actual QUIC admission",
        )?;
        if i % 64 == 63 {
            eprintln!("pressure: {} actual QUIC admissions", i + 1);
        }
    }
    active(shared, &hold)?;
    let status = unary(connection, json!({"method":"hub.status","target":expected["target"],"correlation_id":"50".repeat(16),"timeout_ms":2000,"params":{},"context":{"actor":expected["actor"]}})).await?;
    if status["type"] != "reply" || status["result"]["pending"] != 256 {
        return Err(format!("actual queue not full: {status}").into());
    }
    let full = snapshot(shared, wal)?;
    // Full identity/custody, not a count-only readiness claim.
    let frames = oracle::native::read_frames(&full)?;
    same(
        &frames.last().ok_or("empty full WAL")?.state["receiver"],
        &expected["pressure"]["full_receiver"],
        "full original receiver",
    )?;
    drop(frames);
    active(shared, &hold)?;
    eprintln!("COGLET_ROUTER_READY");
    let mut input = tokio::io::stdin();
    let mut output = tokio::io::stdout();
    for step in steps {
        if step.get("send").is_some() {
            active(shared, &hold)?;
            let frame = wire::read_frame(&mut input).await?;
            same(
                &frame,
                &expected["requests"]["inbox"],
                "neutral overflow input",
            )?;
            let before = snapshot(shared, wal)?;
            let reply = unary(connection, frame.clone()).await?;
            same(
                &reply,
                &json!({"type":"error","correlation_id":frame["correlation_id"],"error":{"code":"resource_exhausted","message":"resource_exhausted","retryable":true}}),
                "complete overflow refusal",
            )?;
            if snapshot(shared, wal)? != before {
                return Err("overflow consumed durable custody".into());
            }
            active(shared, &hold)?;
            wire::write_frame(&mut output, &reply).await?;
            output.flush().await?;
        } else if step.get("match").is_none() {
            return Err("unsupported pressure step".into());
        }
    }
    // No cancellation/abort of the guest to manufacture a completed boundary.
    let reply = tokio::time::timeout(Duration::from_secs(12), hold).await???;
    let id = expected["requests"]["hold"]["correlation_id"]
        .as_str()
        .ok_or("hold id")?;
    same(
        &reply,
        &json!({"type":"reply","correlation_id":id,"result":expected["receiver"]["final"]["operations"][id]["response"]}),
        "actual native completion",
    )?;
    // First strict observation precedes all teardown, recovery or new work.
    verify(&snapshot(shared, wal)?, expected, 0)?;
    // Observe the real recovery driver's first materialization as a positive
    // control for the prefix oracle. No direct apply/drain/recovery invocation.
    let first = &admissions[0]["request"]["correlation_id"];
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let reply = unary(connection, json!({"method":"hub.receipt","target":expected["target"],"correlation_id":"51".repeat(16),"timeout_ms":2000,"params":{"operation_id":first},"context":{"actor":expected["actor"]}})).await?;
            if reply["result"]["state"] == "applied" {
                same(&reply["result"], &json!({"operation_id":first,"state":"applied","step":1,"error":null}), "original admission materialized receipt")?;
                break Ok::<(), Error>(());
            }
            if reply["result"]["state"] != "queued" { return Err(format!("admission not retained: {reply}").into()); }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }).await??;
    verify(&snapshot(shared, wal)?, expected, 1)
}

fn state(state: &Value, expected: &Value) -> Result<(usize, usize, bool), Error> {
    let admissions = expected["pressure"]["admissions"]
        .as_array()
        .ok_or("admissions")?;
    let operations = state["receiver"]["operations"]
        .as_object()
        .ok_or("operations")?;
    let n = operations
        .len()
        .checked_sub(3)
        .ok_or("missing prerequisite operations")?;
    if n > 255 {
        return Err("extra pressure operation/overflow custody".into());
    }
    let complete = state["runtime"]["step"] == 2;
    let hold_id = expected["requests"]["hold"]["correlation_id"]
        .as_str()
        .ok_or("hold id")?;
    let mut receiver = expected["receiver"]["held"].clone();
    for row in &admissions[..n] {
        let id = row["request"]["correlation_id"].as_str().ok_or("op id")?;
        let mid = row["request"]["params"]["message"]["id"]
            .as_str()
            .ok_or("message id")?;
        receiver["operations"][id] = row["saved"].clone();
        receiver["pending"]
            .as_array_mut()
            .ok_or("pending")?
            .push(json!(id));
        receiver["messages"][mid] = expected["pressure"]["full_receiver"]["messages"][mid].clone();
        receiver["audit"]
            .as_array_mut()
            .ok_or("audit")?
            .push(row["audit"].clone());
    }
    if complete {
        if n != 255 {
            return Err("native guest ended before full pressure admission".into());
        }
        receiver["active_step"] = Value::Null;
        receiver["pending"]
            .as_array_mut()
            .ok_or("pending")?
            .remove(0);
        receiver["operations"][hold_id] =
            expected["receiver"]["final"]["operations"][hold_id].clone();
        receiver["audit"].as_array_mut().ok_or("audit")?.push(
            expected["receiver"]["final"]["audit"]
                .as_array()
                .ok_or("final audit")?
                .last()
                .ok_or("hold audit")?
                .clone(),
        );
        same(
            &state["runtime"]["unresolved_attempt"],
            &Value::Null,
            "finished native attempt",
        )?;
    } else {
        same(&state["runtime"]["step"], &json!(1), "held committed step")?;
        let attempt = &state["runtime"]["unresolved_attempt"];
        if !attempt.is_object() {
            return Err("pressure missing unresolved native attempt".into());
        }
        for (key, want) in [
            ("step", json!(1)),
            ("trace_id", expected["schedule"]["trace_id"].clone()),
            ("budgets", expected["manifest"]["budgets"].clone()),
        ] {
            same(&attempt[key], &want, key)?;
        }
        let events = attempt["events"].as_array().ok_or("native events")?;
        if events.len() != 1 {
            return Err("extra held native events".into());
        }
        let time = events[0]["logical_time"].as_u64().ok_or("held time")?;
        same(
            &events[0],
            &json!({"source":expected["target"],"kind":"runtime.manage_step","seq":1,"logical_time":time,"payload":{},"correlation_id":hold_id}),
            "held wake",
        )?;
    }
    let mut applied = 0;
    let mut raw = String::new();
    let mut changes = Vec::new();
    let mut queue = if complete {
        Vec::new()
    } else {
        vec![json!([
            1,
            state["runtime"]["unresolved_attempt"]["events"][0]
        ])]
    };
    let mut queued_seen = false;
    for row in &admissions[..n] {
        let id = row["request"]["correlation_id"].as_str().ok_or("op id")?;
        match operations
            .get(id)
            .ok_or("missing original pressure operation")?["receipt"]["state"]
            .as_str()
        {
            Some("queued") => queued_seen = true,
            Some("applied") if complete && !queued_seen => {
                let before = if raw.is_empty() {
                    Value::Null
                } else {
                    json!(raw)
                };
                raw.push_str(row["line"].as_str().ok_or("independent line")?);
                changes.push(json!({"actor":expected["actor"],"ticket":null,"target":expected["target"],"audit_id":id,"method":"hub.inbox","path":"/data/inbox.jsonl","before":before,"after":raw}));
                receiver["operations"][id]["receipt"] =
                    json!({"operation_id":id,"state":"applied","step":1,"error":null});
                receiver["pending"]
                    .as_array_mut()
                    .ok_or("pending")?
                    .remove(0);
                let mut audit = row["audit"].clone();
                audit["step"] = json!(1);
                audit["outcome"] = json!("applied");
                audit["before_hash"] = expected["pressure"]["hashes"][applied].clone();
                audit["after_hash"] = expected["pressure"]["hashes"][applied + 1].clone();
                receiver["audit"].as_array_mut().ok_or("audit")?.push(audit);
                let observed = &state["router"]["queue"][applied];
                let time = observed[1]["logical_time"]
                    .as_u64()
                    .ok_or("inbox wake time")?;
                if time > state["runtime"]["time"].as_u64().ok_or("runtime time")? {
                    return Err("future inbox wake".into());
                }
                queue.push(json!([2+applied, {"source":expected["target"],"kind":"runtime.inbox","seq":2+applied,"logical_time":time,"payload":{"index":applied,"id":row["request"]["params"]["message"]["id"]},"correlation_id":row["request"]["params"]["message"]["event"]["correlation_id"]}]));
                applied += 1;
            }
            _ => {
                return Err(
                    "pressure admission lost, reordered, failed or prematurely applied".into(),
                );
            }
        }
    }
    same(
        &state["receiver"],
        &receiver,
        "complete retained original ledger/audit",
    )?;
    same(
        &state["router"]["queue"],
        &json!(queue),
        "exact inbox wakes",
    )?;
    same(
        &state["router"]["next_ordinal"],
        &json!(2 + applied),
        "arrival ordinal",
    )?;
    same(
        &state["runtime"]["next_source_seq"],
        &json!(2 + applied),
        "native source count",
    )?;
    same(
        &state["runtime"]["trace_id"],
        &expected["schedule"]["trace_id"],
        "trace identity",
    )?;
    if applied == 0 {
        same(
            &state["staged_boundary"],
            &Value::Null,
            "no premature append",
        )?;
    } else {
        let mut staged_runtime = state["runtime"].clone();
        staged_runtime["files"]["/data/inbox.jsonl"] = json!(raw);
        staged_runtime["inbox_wakes"] = json!((0..applied).collect::<Vec<_>>());
        same(
            &state["staged_boundary"],
            &json!({"runtime":staged_runtime,"changes":changes}),
            "atomic exact staged inbox prefix",
        )?;
    }
    let mut projection = state.clone();
    projection["staged_boundary"] = Value::Null; // Already checked in full above.
    oracle::common(&projection, expected)?;
    Ok((n, applied, complete))
}

fn require_materialized(s: &Value, expected: &Value, minimum: usize) -> Result<(), Error> {
    if state(s, expected)?.1 < minimum {
        return Err("applied wire receipt lacks original-WAL materialization custody".into());
    }
    Ok(())
}

pub fn verify(raw: &[u8], expected: &Value, min_applied: usize) -> Result<(), Error> {
    let frames = oracle::native::read_frames(raw)?;
    check_frames(&frames, expected, true)?;
    let last = &frames.last().ok_or("empty WAL")?.state;
    require_materialized(last, expected, min_applied)?;
    // Bind the observed applied wire receipt to independent original-WAL proof.
    // The actual abort-commit frame precedes the recovery driver's first append.
    let all_queued = &frames
        .iter()
        .find(|f| f.journal["status"] == "aborted")
        .ok_or("missing actual native abort")?
        .state;
    if state(all_queued, expected)?.1 != 0 || require_materialized(all_queued, expected, 1).is_ok()
    {
        return Err("applied wire receipt paired with all-queued original WAL was accepted".into());
    }
    // Mutate ACTUAL observed state projections. Never rewrite the source WAL.
    for field in [
        "operations",
        "pending",
        "messages",
        "audit",
        "cancellations",
    ] {
        let mut mutant = last.clone();
        mutant["receiver"][field] = json!("corrupt");
        if state(&mutant, expected).is_ok() {
            return Err(format!("pressure {field} mutant accepted").into());
        }
    }
    let id = expected["pressure"]["admissions"][0]["request"]["correlation_id"]
        .as_str()
        .ok_or("first admission")?;
    for path in [
        format!("/receiver/operations/{id}/scope/actor"),
        format!("/receiver/operations/{id}/intent"),
        format!("/receiver/operations/{id}/receipt/operation_id"),
        "/receiver/audit/0/before_hash".into(),
        "/router/next_ordinal".into(),
        "/runtime/next_source_seq".into(),
    ] {
        let mut mutant = last.clone();
        *mutant.pointer_mut(&path).ok_or("mutation target missing")? = json!("corrupt");
        if state(&mutant, expected).is_ok() {
            return Err(format!("pressure exact-binding mutant accepted: {path}").into());
        }
    }
    let mut mutant = last.clone();
    mutant["receiver"]["operations"]
        .as_object_mut()
        .ok_or("operations")?
        .remove(id);
    if state(&mutant, expected).is_ok() {
        return Err("pressure missing original operation mutant accepted".into());
    }
    if !last["staged_boundary"].is_null() {
        for path in [
            "/staged_boundary/changes/0/actor",
            "/staged_boundary/changes/0/after",
            "/staged_boundary/runtime/files/~1data~1inbox.jsonl",
            "/staged_boundary/runtime/inbox_wakes",
        ] {
            let mut mutant = last.clone();
            *mutant.pointer_mut(path).ok_or("staged mutation target")? = json!("corrupt");
            if state(&mutant, expected).is_ok() {
                return Err(format!("pressure staged mutation accepted: {path}").into());
            }
        }
    }
    // A final-only oracle would miss this transient admission-frame append.
    let mut intermediate = frames
        .iter()
        .find(|f| {
            f.state["runtime"]["step"] == 1
                && f.state["receiver"]["pending"]
                    .as_array()
                    .is_some_and(|p| p.len() == 128)
        })
        .ok_or("missing original pressure midpoint")?
        .state
        .clone();
    intermediate["runtime"]["files"]["/data/inbox.jsonl"] = json!("7b7d0a");
    if state(&intermediate, expected).is_ok() {
        return Err("pressure transient append mutant accepted".into());
    }
    let mut journals: Vec<_> = frames
        .iter()
        .filter(|f| !f.journal.is_null())
        .cloned()
        .collect();
    journals.last_mut().ok_or("missing native journal")?.journal["record_hash"] =
        json!("ff".repeat(32));
    if oracle::journal(&journals, expected, 2).is_ok() {
        return Err("pressure inner journal hash mutant accepted".into());
    }
    let mut mutant = last.clone();
    mutant["runtime"]["files"]["/data/inbox.jsonl"] = json!("7b7d0a");
    if state(&mutant, expected).is_ok() {
        return Err("pressure premature inbox mutant accepted".into());
    }
    Ok(())
}

fn check_frames(
    frames: &[oracle::native::Frame],
    expected: &Value,
    final_state: bool,
) -> Result<(), Error> {
    let mut old = (0, 0, false);
    let mut observed = false;
    for frame in frames {
        let s = &frame.state;
        if observed
            || (s["runtime"]["step"] == 1 && s["runtime"]["unresolved_attempt"].is_object())
            || s["runtime"]["step"] == 2
        {
            let next = state(s, expected)?;
            if next.0 < old.0 || next.1 < old.1 || old.2 && !next.2 {
                return Err("pressure custody rolled backwards".into());
            }
            old = next;
            observed = true;
        } else if s["runtime"]["files"].get("/data/inbox.jsonl").is_some()
            || !s["staged_boundary"].is_null()
        {
            return Err("inbox appended before active pressure fence".into());
        }
    }
    if !observed || old.0 != 255 || old.2 != final_state {
        return Err("missing full/final pressure checkpoint".into());
    }
    oracle::journal(frames, expected, if final_state { 2 } else { 1 })
}
