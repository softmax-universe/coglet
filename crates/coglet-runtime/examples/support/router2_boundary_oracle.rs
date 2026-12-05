//! Independent, nonrepairing original-WAL observer for active-boundary inbox.
//! Expectations are neutral Python inputs, not successful wire replies. Observe
//! queued/cancelled custody while a real native attempt remains unresolved, then
//! again after its actual completion and before/after receiver reopen.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
#[allow(dead_code)]
#[path = "router2_native_oracle.rs"]
pub(crate) mod native;
type Error = Box<dyn std::error::Error + Send + Sync>;

fn same(got: &Value, want: &Value, what: &str) -> Result<(), Error> {
    if got == want {
        Ok(())
    } else {
        Err(format!("boundary {what} differs: got {got} expected {want}").into())
    }
}

pub fn check_baseline(raw: &[u8], expected: &Value) -> Result<(), Error> {
    let frames = native::read_frames(raw)?;
    let last = &frames.last().ok_or("empty WAL")?.state;
    common(last, expected)?;
    if last["receiver"]["pending"] != json!([]) || last["receiver"]["active_step"] != Value::Null {
        return Err("baseline has pending work".into());
    }
    same(
        &last["runtime"]["step"],
        &json!(1),
        "baseline committed step",
    )?;
    journal(&frames, expected, 1)
}

pub(crate) fn common(state: &Value, expected: &Value) -> Result<(), Error> {
    same(
        &state["runtime"]["files"],
        &expected["files"],
        "entire runtime files (no inbox append)",
    )?;
    same(
        &state["runtime"]["manifest"],
        &expected["manifest"],
        "manifest",
    )?;
    same(
        &state["staged_boundary"],
        &Value::Null,
        "no staged boundary",
    )?;
    same(&state["dispatches"], &json!({}), "no dispatches")?;
    same(&state["dispatch_order"], &json!([]), "no dispatch order")?;
    let mut wanted = expected["managed"].clone();
    wanted["recovery"]["delegation"] = expected["delegation"].clone();
    // Managed state has additional pinned install data; compare every lifecycle
    // and recovery authority field independently rather than borrow live values.
    for (key, value) in wanted.as_object().ok_or("managed expectation")? {
        same(&state["managed"][key], value, key)?;
    }
    Ok(())
}

fn check(frames: &[native::Frame], expected: &Value, phase: &str) -> Result<(), Error> {
    // No later restoration may erase an observable mid-step inbox append.
    // Inspect EVERY durable state, including non-journal admission/cancel frames.
    for frame in frames {
        for files in [
            &frame.state["runtime"]["files"],
            &frame.state["staged_boundary"]["runtime"]["files"],
        ] {
            if files.get("/data/inbox.jsonl").is_some() {
                return Err("intermediate durable inbox append".into());
            }
        }
        if frame.state["runtime"]["files"].is_object() {
            same(
                &frame.state["runtime"]["files"],
                &expected["files"],
                "all original frame files",
            )?;
        }
    }
    let state = &frames.last().ok_or("empty WAL")?.state;
    common(state, expected)?;
    let receiver = expected["receiver"].get(phase).ok_or("unknown phase")?;
    same(
        &state["receiver"],
        receiver,
        "complete original receiver ledger/audit",
    )?;
    same(
        &state["runtime"]["next_source_seq"],
        &json!(2),
        "native wake count",
    )?;
    same(
        &state["runtime"]["trace_id"],
        &expected["schedule"]["trace_id"],
        "native trace",
    )?;
    if phase == "final" {
        same(
            &state["runtime"]["step"],
            &json!(2),
            "completed native attempts",
        )?;
        same(
            &state["runtime"]["unresolved_attempt"],
            &Value::Null,
            "no unresolved attempt",
        )?;
        same(&state["router"]["queue"], &json!([]), "no router queue")?;
        journal(frames, expected, 2)
    } else {
        same(
            &state["runtime"]["step"],
            &json!(1),
            "active attempt has not advanced committed step",
        )?;
        let attempt = &state["runtime"]["unresolved_attempt"];
        if !attempt.is_object() {
            return Err("missing actual native unresolved-attempt fence".into());
        }
        for (key, want) in [
            ("step", json!(1)),
            ("trace_id", expected["schedule"]["trace_id"].clone()),
            ("budgets", expected["manifest"]["budgets"].clone()),
        ] {
            same(&attempt[key], &want, key)?;
        }
        let events = attempt["events"].as_array().ok_or("unresolved events")?;
        if events.len() != 1
            || events[0]["correlation_id"] != expected["requests"]["hold"]["correlation_id"]
            || events[0]["kind"] != "runtime.manage_step"
            || events[0]["source"] != expected["target"]
            || events[0]["seq"] != 1
            || events[0]["payload"] != json!({})
        {
            return Err("unresolved attempt is not the original native wake".into());
        }
        journal(frames, expected, 1)
    }
}

pub fn checkpoint(raw: &[u8], expected: &Value, phase: &str) -> Result<(), Error> {
    check(&native::read_frames(raw)?, expected, phase)
}

pub(crate) fn journal(
    frames: &[native::Frame],
    expected: &Value,
    count: usize,
) -> Result<(), Error> {
    let records: Vec<_> = frames.iter().filter(|f| !f.journal.is_null()).collect();
    if records.len() != count || frames.iter().any(|f| f.log_stream.is_some()) {
        return Err("native no-op journal count/log effects differ".into());
    }
    let mut previous = Value::Null;
    let mut previous_time = 0;
    for (i, frame) in records.iter().enumerate() {
        let record = &frame.journal;
        let mut keys: std::collections::BTreeSet<&str> = expected["journal"]
            .as_object()
            .ok_or("journal expectation")?
            .keys()
            .map(String::as_str)
            .collect();
        keys.extend([
            "step",
            "seed",
            "previous",
            "engine",
            "events",
            "usage",
            "status",
            "record_hash",
            "logical_time",
        ]);
        if i != 0 {
            keys.insert("failure");
        }
        let actual: std::collections::BTreeSet<&str> = record
            .as_object()
            .ok_or("journal map")?
            .keys()
            .map(String::as_str)
            .collect();
        if actual != keys {
            return Err("native journal is not the closed expected shape".into());
        }
        for (key, want) in expected["journal"]
            .as_object()
            .ok_or("journal expectation")?
        {
            same(&record[key], want, key)?;
        }
        same(&record["step"], &json!(i), "journal step")?;
        same(&record["seed"], &json!(seed(i)?), "native seed")?;
        same(&record["previous"], &previous, "inner journal chain")?;
        let mut unhashed = record.clone();
        unhashed
            .as_object_mut()
            .ok_or("journal object")?
            .remove("record_hash");
        let hash = hex::encode(Sha256::digest(coglet_proto::wire::encode(&unhashed)?));
        same(
            &record["record_hash"],
            &json!(hash),
            "inner journal checksum",
        )?;
        previous = record["record_hash"].clone();
        let time = record["logical_time"].as_u64().ok_or("logical time")?;
        if time < previous_time {
            return Err("native clock moved backward".into());
        }
        previous_time = time;
        let id = if i == 0 {
            &expected["requests"]["first"]["correlation_id"]
        } else {
            &expected["requests"]["hold"]["correlation_id"]
        };
        same(
            &record["events"],
            &json!([{"source":expected["target"],"kind":"runtime.manage_step","seq":i,"logical_time":time,"payload":{},"correlation_id":id}]),
            "native wake identity",
        )?;
        same(
            &record["engine"]["policy"],
            &expected["manifest"]["budgets"]["compute_mode"],
            "engine policy",
        )?;
        if record["engine"]["build"].as_str().is_none_or(str::is_empty)
            || record["usage"]["compute"].as_u64().unwrap_or(0) == 0
        {
            return Err("missing actual engine execution evidence".into());
        }
        if i == 0 {
            same(
                &record["status"],
                &json!("committed"),
                "first native commit",
            )?;
            same(&record["failure"], &Value::Null, "first native failure")?;
        } else {
            same(&record["status"], &json!("aborted"), "bounded native abort")?;
            same(
                &record["failure"],
                &json!({"kind":"wall","error":{"code":"deadline_exceeded","message":"DeadlineExceeded","retryable":false}}),
                "exact native wall failure",
            )?;
        }
        same(
            &frame.state["runtime"]["files"],
            &expected["files"],
            "atomic unchanged native files",
        )?;
        same(
            &frame.state["runtime"]["step"],
            &json!(i + 1),
            "atomic native step",
        )?;
    }
    Ok(())
}

fn seed(step: usize) -> Result<u64, Error> {
    let raw = coglet_proto::wire::encode(&json!([1, step]))?;
    let bytes = Sha256::digest(raw);
    Ok(u64::from_be_bytes(bytes[..8].try_into()?))
}

pub fn verify(raw: &[u8], expected: &Value) -> Result<(), Error> {
    let frames = native::read_frames(raw)?;
    check(&frames, expected, "final")?;
    // Corrupt ACTUAL original-state projections, not hand-built expected rows.
    for field in [
        "operations",
        "pending",
        "cancellations",
        "messages",
        "audit",
    ] {
        let mut mutant = frames.clone();
        mutant.last_mut().ok_or("empty WAL")?.state["receiver"][field] = json!("corrupt");
        if check(&mutant, expected, "final").is_ok() {
            return Err(format!("actual boundary {field} mutant accepted").into());
        }
    }
    let mut mutant = frames.clone();
    mutant.last_mut().ok_or("empty WAL")?.state["runtime"]["files"]["/data/inbox.jsonl"] =
        json!("7b7d0a");
    if check(&mutant, expected, "final").is_ok() {
        return Err("actual inbox append mutant accepted".into());
    }
    let mut mutant = frames.clone();
    mutant
        .iter_mut()
        .find(|f| !f.journal.is_null())
        .ok_or("no native journal")?
        .journal["record_hash"] = json!("ff".repeat(32));
    if check(&mutant, expected, "final").is_ok() {
        return Err("actual native innerhash mutant accepted".into());
    }
    let mut mutant = frames.clone();
    let intermediate = mutant
        .iter_mut()
        .skip(1)
        .find(|f| f.journal.is_null())
        .ok_or("missing intermediate non-journal custody")?;
    intermediate.state["runtime"]["files"]["/data/inbox.jsonl"] = json!("7b7d0a");
    if check(&mutant, expected, "final").is_ok() {
        return Err("transient intermediate append mutant accepted".into());
    }
    let mut partial = raw.to_vec();
    partial.pop();
    if native::read_frames(&partial).is_ok() {
        return Err("partial original WAL accepted".into());
    }
    Ok(())
}
