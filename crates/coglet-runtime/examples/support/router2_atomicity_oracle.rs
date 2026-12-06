//! Independent, nonrepairing original-WAL observer for queued revocation.
//! Expectations are neutral Python inputs (`phases.*`), never wire replies or
//! production state. Every durable frame is inspected so a transient applied
//! write cannot be erased by a later restoration.
use serde_json::{Value, json};
#[allow(dead_code)]
#[path = "router2_boundary_oracle.rs"]
pub(crate) mod boundary;
use boundary::native;
type Error = Box<dyn std::error::Error + Send + Sync>;

/// First differing paths only: a failing proof names what differs, never the whole ledger.
fn paths(got: &Value, want: &Value, at: String, out: &mut Vec<String>) {
    if out.len() >= 6 || got == want {
        return;
    }
    match (got, want) {
        (Value::Object(g), Value::Object(w)) => {
            for key in g.keys().chain(w.keys().filter(|k| !g.contains_key(*k))) {
                paths(
                    g.get(key).unwrap_or(&Value::Null),
                    w.get(key).unwrap_or(&Value::Null),
                    format!("{at}/{key}"),
                    out,
                );
            }
        }
        (Value::Array(g), Value::Array(w)) if g.len() == w.len() => {
            for (i, (x, y)) in g.iter().zip(w).enumerate() {
                paths(x, y, format!("{at}[{i}]"), out);
            }
        }
        _ => {
            let cut = |v: &Value| v.to_string().chars().take(160).collect::<String>();
            out.push(format!("{at}: got {} want {}", cut(got), cut(want)));
        }
    }
}

fn same(got: &Value, want: &Value, what: &str) -> Result<(), Error> {
    if got == want {
        Ok(())
    } else {
        let mut out = vec![];
        paths(got, want, String::new(), &mut out);
        Err(format!("atomicity {what} differs: {}", out.join("; ")).into())
    }
}

fn check(frames: &[native::Frame], expected: &Value, phase: &str) -> Result<(), Error> {
    let want = expected["phases"]
        .get(phase)
        .ok_or("unknown atomicity phase")?;
    for frame in frames {
        for files in [
            &frame.state["runtime"]["files"],
            &frame.state["staged_boundary"]["runtime"]["files"],
        ] {
            for path in expected["never_applied"]
                .as_array()
                .ok_or("never_applied")?
            {
                if files.get(path.as_str().ok_or("path")?).is_some() {
                    return Err(
                        format!("revoked write materialized {path} in a durable frame").into(),
                    );
                }
            }
        }
    }
    let state = &frames.last().ok_or("empty WAL")?.state;
    same(
        &state["receiver"],
        &want["receiver"],
        "complete original receiver ledger/audit",
    )?;
    same(
        &state["runtime"]["files"],
        &want["files"],
        "entire runtime files",
    )?;
    same(
        &state["runtime"]["manifest"],
        &expected["manifest"],
        "manifest",
    )?;
    match &want["staged"] {
        Value::Null => same(
            &state["staged_boundary"],
            &Value::Null,
            "no staged boundary",
        )?,
        staged => {
            same(
                &state["staged_boundary"]["changes"],
                &staged["changes"],
                "staged changes",
            )?;
            same(
                &state["staged_boundary"]["runtime"]["files"],
                &staged["files"],
                "staged runtime files",
            )?;
        }
    }
    same(&state["dispatches"], &json!({}), "no dispatches")?;
    same(&state["dispatch_order"], &json!([]), "no dispatch order")?;
    let mut managed = expected["managed"].clone();
    managed["recovery"]["delegation"] = expected["delegation"].clone();
    for (key, value) in managed.as_object().ok_or("managed expectation")? {
        same(&state["managed"][key], value, key)?;
    }
    same(
        &state["runtime"]["trace_id"],
        &expected["schedule"]["trace_id"],
        "native trace",
    )?;
    if want["fenced"] == json!(true) {
        same(
            &state["runtime"]["step"],
            &json!(1),
            "committed step while fenced",
        )?;
        let attempt = &state["runtime"]["unresolved_attempt"];
        let events = attempt["events"]
            .as_array()
            .ok_or("missing native unresolved-attempt fence")?;
        if events.len() != 1
            || events[0]["correlation_id"] != expected["requests"]["hold"]["correlation_id"]
        {
            return Err("unresolved attempt is not the original native wake".into());
        }
        boundary::journal(frames, expected, 1)
    } else {
        same(
            &state["runtime"]["unresolved_attempt"],
            &Value::Null,
            "no unresolved attempt",
        )?;
        same(
            &state["runtime"]["step"],
            &json!(2),
            "completed native attempts",
        )?;
        same(&state["router"]["queue"], &json!([]), "no router queue")?;
        boundary::journal(frames, expected, 2)
    }
}

pub fn checkpoint(raw: &[u8], expected: &Value, phase: &str) -> Result<(), Error> {
    check(&native::read_frames(raw)?, expected, phase)
}

/// Final proof plus mutants over the ACTUAL original WAL projection.
pub fn verify(raw: &[u8], expected: &Value) -> Result<(), Error> {
    let phase = expected["final_phase"].as_str().ok_or("final phase")?;
    let frames = native::read_frames(raw)?;
    check(&frames, expected, phase)?;
    for field in ["operations", "pending", "audit"] {
        let mut mutant = frames.clone();
        mutant.last_mut().ok_or("empty WAL")?.state["receiver"][field] = json!("corrupt");
        if check(&mutant, expected, phase).is_ok() {
            return Err(format!("actual atomicity {field} mutant accepted").into());
        }
    }
    let ticketed = expected["requests"]["ticketed"]["params"]["path"]
        .as_str()
        .ok_or("ticketed path")?;
    let mut mutant = frames.clone();
    mutant.last_mut().ok_or("empty WAL")?.state["runtime"]["files"][ticketed] = json!("7b7d0a");
    if check(&mutant, expected, phase).is_ok() {
        return Err("applied revoked write mutant accepted".into());
    }
    let mut mutant = frames.clone();
    let op = expected["requests"]["ticketed"]["correlation_id"]
        .as_str()
        .ok_or("op")?;
    mutant.last_mut().ok_or("empty WAL")?.state["receiver"]["operations"][op]["receipt"]["state"] =
        json!("applied");
    if check(&mutant, expected, phase).is_ok() {
        return Err("applied-receipt mutant accepted".into());
    }
    let mut partial = raw.to_vec();
    partial.pop();
    if native::read_frames(&partial).is_ok() {
        return Err("partial original WAL accepted".into());
    }
    Ok(())
}
