//! Independent original-WAL and reply oracle for the router2 `hub.actions` logical-expiry case.
//!
//! The expectation is produced by `generate_router2_action_cases.py --expected` from the
//! schedule and the qualified counter bytes, never from an observed reply. The strict framed
//! CBOR reader and the native lifecycle/journal checks are the existing
//! `router2_native_oracle.rs` (the peer declares it as `native_oracle`); this module adds
//! what an expired action must and must not leave in the ORIGINAL WAL:
//!
//! * one `receiver.rejected_actions` row per original expired request, keyed by the request
//!   ID, carrying the exact request and a closed `accepted=false` `deadline_exceeded`
//!   `action-accept` (the original message is compared exactly);
//! * rows are append-only and immutable across every committed frame;
//! * no dispatch, dispatch order, operation row, audit row, wake, pending work, staged
//!   boundary, journal action/event or file effect; the supervised clock anchor is created
//!   once at runtime time zero and never changes.
use super::native_oracle::{self as native, Frame};
use serde_json::{Value, json};
use std::path::Path;
type Error = Box<dyn std::error::Error + Send + Sync>;
pub const MESSAGE: &str = "Runtime deadline expired before admission";

fn keys(value: &Value, want: &[&str], what: &str) -> Result<(), Error> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("{what} not an object"))?;
    let mut got: Vec<&str> = object.keys().map(String::as_str).collect();
    got.sort_unstable();
    let mut want = want.to_vec();
    want.sort_unstable();
    if got != want {
        return Err(format!("{what} is not the closed shape {want:?}: {got:?}").into());
    }
    Ok(())
}

fn text(value: &Value, what: &str) -> Result<(), Error> {
    match value.as_str() {
        Some(s) if !s.is_empty() && s.len() <= 256 => Ok(()),
        _ => Err(format!("{what} must be non-empty bounded text").into()),
    }
}

/// Closed `action-accept` rejection for exactly this action; used for replies and WAL rows.
fn check_accept(accept: &Value, action: &Value, what: &str) -> Result<(), Error> {
    keys(accept, &["id", "correlation_id", "accepted", "error"], what)?;
    if accept["accepted"] != json!(false)
        || accept["id"] != action["id"]
        || accept["correlation_id"] != action["correlation_id"]
    {
        return Err(
            format!("{what} is not the terminal rejection of this action: {accept}").into(),
        );
    }
    keys(&accept["error"], &["code", "message", "retryable"], what)?;
    if accept["error"]["code"] != "deadline_exceeded"
        || accept["error"]["retryable"] != json!(false)
    {
        return Err(format!("{what} error is not non-retryable deadline_exceeded").into());
    }
    if accept["error"]["message"] != MESSAGE {
        return Err(format!("{what} changed original rejection message").into());
    }
    Ok(())
}

fn canonical(reply: &Value, request: &Value, code: &str, retryable: bool) -> Result<(), Error> {
    let want = json!({"type":"error","correlation_id":request["correlation_id"],
        "error":{"code":code,"message":code,"retryable":retryable}});
    if reply != &want {
        return Err(format!("expected closed {code} error, got {reply}").into());
    }
    Ok(())
}

/// Reply contract per schedule-derived action kind. `prior` is the first reply of the ID.
pub fn check_reply(
    kind: &str,
    request: &Value,
    reply: &Value,
    prior: Option<&Value>,
) -> Result<(), Error> {
    match kind {
        "expired" | "retry" => {
            keys(
                reply,
                &["type", "correlation_id", "result"],
                "expired reply",
            )?;
            if reply["type"] != "reply" || reply["correlation_id"] != request["correlation_id"] {
                return Err("expired action did not get a correlated terminal reply".into());
            }
            check_accept(
                &reply["result"],
                &request["params"]["action"],
                "reply accept",
            )?;
            if kind == "retry" && prior != Some(reply) {
                return Err("original-ID retry did not return the original accept".into());
            }
            Ok(())
        }
        "conflict" => {
            native::check_error(reply)?;
            canonical(reply, request, "conflict", false)
        }
        "control" => canonical(reply, request, "unavailable", true),
        // Missing grants and expired grants are authority failures, never action expiry.
        "foreign" | "grant-expired" => {
            native::check_error(reply)?;
            canonical(reply, request, "permission_denied", false)
        }
        other => Err(format!("unknown action kind {other}").into()),
    }
}

fn rejected(state: &Value) -> Option<&serde_json::Map<String, Value>> {
    state["receiver"]["rejected_actions"].as_object()
}

/// Validate complete original accepts without lossy normalization.
fn normalize(frames: &[Frame]) -> Result<Vec<Frame>, Error> {
    let mut out = frames.to_vec();
    for frame in &mut out {
        let Some(rows) = frame.state["receiver"]["rejected_actions"].as_object_mut() else {
            continue;
        };
        for (id, row) in rows.iter_mut() {
            let action = row["request"]["params"]["action"].clone();
            check_accept(&row["accept"], &action, &format!("row {id} accept"))?;
            // Preserve the complete original accept, including its message.
        }
    }
    Ok(out)
}

pub fn check(frames: &[Frame], expected: &Value) -> Result<(), Error> {
    let normalized = normalize(frames)?;
    native::check(&normalized, expected)?;
    // Custody is append-only and immutable through the whole history.
    let mut seen: Option<&serde_json::Map<String, Value>> = None;
    for frame in &normalized {
        let Some(rows) = rejected(&frame.state) else {
            continue;
        };
        if let Some(previous) = seen {
            for (id, row) in previous {
                if rows.get(id) != Some(row) {
                    return Err(format!("rejected action {id} was altered or removed").into());
                }
            }
        }
        seen = Some(rows);
    }
    // The supervised clock epoch starts at runtime time zero and is created once.
    let steps = expected["steps"].as_u64().ok_or("steps")?;
    let mut anchor: Option<&Value> = None;
    for frame in &normalized {
        let current = &frame.state["clock_anchor"];
        match (anchor, current.is_null()) {
            (Some(first), _) if first != current => {
                return Err("supervised clock anchor changed".into());
            }
            (None, false) => {
                keys(
                    current,
                    &["boot", "boot_micros", "runtime_micros"],
                    "clock anchor",
                )?;
                text(&current["boot"], "anchor boot")?;
                current["boot_micros"]
                    .as_u64()
                    .ok_or("anchor boot_micros")?;
                if current["runtime_micros"] != json!(0) {
                    return Err("clock epoch did not start at runtime time zero".into());
                }
                anchor = Some(current);
            }
            _ => {}
        }
    }
    if steps > 0 && anchor.is_none() {
        return Err("no supervised clock anchor after a committed native step".into());
    }
    Ok(())
}

/// In-flight original WAL must already equal a whole expectation (no corruption controls).
pub fn verify_live(wal: &Path, expected: &Value) -> Result<(), Error> {
    check(&native::read_frames(&std::fs::read(wal)?)?, expected)
}

/// Retirement check plus corruption controls on the ACTUAL parsed projection.
pub fn verify(wal: &Path, expected: &Value) -> Result<(), Error> {
    let raw = std::fs::read(wal)?;
    let frames = native::read_frames(&raw)?;
    check(&frames, expected)?;
    let last = frames.len() - 1;
    let rows = rejected(&frames[last].state).ok_or("final state has no rejected actions")?;
    let first = rows
        .keys()
        .next()
        .ok_or("no rejected action custody")?
        .clone();
    type Mutator = Box<dyn Fn(&mut Value)>;
    let mutants: Vec<(&str, Mutator)> = vec![
        (
            "row removed",
            Box::new({
                let f = first.clone();
                move |s| {
                    s["receiver"]["rejected_actions"]
                        .as_object_mut()
                        .unwrap()
                        .remove(&f);
                }
            }),
        ),
        (
            "accepted",
            Box::new({
                let f = first.clone();
                move |s| s["receiver"]["rejected_actions"][&f]["accept"]["accepted"] = json!(true)
            }),
        ),
        ("dispatch", Box::new(|s| s["dispatches"] = json!({"x": {}}))),
        (
            "dispatch order",
            Box::new(|s| s["dispatch_order"] = json!(["x"])),
        ),
        (
            "anchor runtime",
            Box::new(|s| s["clock_anchor"]["runtime_micros"] = json!(7)),
        ),
    ];
    for (name, mutate) in mutants {
        let mut mutant = frames.clone();
        mutate(&mut mutant[last].state);
        if check(&mutant, expected).is_ok() {
            return Err(format!("actual WAL corruption accepted: {name}").into());
        }
    }
    if std::fs::read(wal)? != raw {
        return Err("oracle changed original WAL".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::process::Command;

    fn expected() -> Value {
        let dir = tempfile::tempdir().unwrap();
        let wasm = dir.path().join("stand-in.wasm");
        std::fs::write(&wasm, b"\0asm\x01\0\0\0").unwrap();
        let tool = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../coglet-runtime/tools/generate_router2_action_cases.py");
        let out = Command::new("python3")
            .arg(tool)
            .args(["--expected", "--wasm"])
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
        let delegation = json!({"signer":key.public().to_string(),
            "signature":hex::encode(key.sign(&coglet_proto::signing::preimage("delegation",&statement).unwrap()).to_bytes()),"statement":statement});
        value["delegation"] = delegation.clone();
        for checkpoint in value["checkpoints"].as_object_mut().unwrap().values_mut() {
            checkpoint["delegation"] = delegation.clone();
        }
        value
    }

    /// WAL-shaped frames: one journal frame per native step carrying that step's state, then a
    /// final quiescent frame; every frame after the first rejection carries the custody rows.
    fn frames_of(want: &Value) -> Vec<Frame> {
        let mut frames = Vec::new();
        let mut previous = Value::Null;
        let anchor = json!({"boot":"boot-1","boot_micros":5,"runtime_micros":0});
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
            let line = want["log_stream"]
                .as_str()
                .unwrap()
                .lines()
                .nth(k)
                .map(|l| format!("{l}\n"));
            frames.push(Frame {
                state: json!({"runtime":{"files":record["output_files"],"step":k + 1},
                    "clock_anchor":anchor,"receiver":{"rejected_actions":{}}}),
                journal,
                log_stream: line,
            });
        }
        let mut state = json!({
            "managed": {"running":want["managed"]["running"],"paused":want["managed"]["paused"],
                "cancellation_pending":false,"recovery_fault":null,
                "operations":{},"recovery":want["managed"]["recovery"]},
            "runtime": {"files":want["files"],"step":want["steps"],"next_source_seq":want["steps"],
                "unresolved_attempt":null,"trace_id":want["schedule"]["trace_id"].clone()},
            "staged_boundary":null,"router":{"queue":[]},"dispatches":{},"dispatch_order":[],
            "clock_anchor":anchor,"receiver": want["receiver"]});
        for (id, op) in want["managed"]["operations"].as_object().unwrap() {
            state["managed"]["operations"][id.as_str()] = json!({
                "intent":op["intent"],"receipt":op["receipt"],"scope":op["scope"]});
        }
        state["managed"]["recovery"]["delegation"] = want["delegation"].clone();
        // Complete original rejection message is part of custody.
        for row in state["receiver"]["rejected_actions"]
            .as_object_mut()
            .unwrap()
            .values_mut()
        {
            row["accept"]["error"]["message"] = json!("Runtime deadline expired before admission");
        }
        // Journal frames after the rows exist show the same custody.
        let rows = state["receiver"]["rejected_actions"].clone();
        let n = frames.len();
        if n > 0 {
            frames[n - 1].state["receiver"]["rejected_actions"] = rows;
        }
        frames.push(Frame {
            state,
            journal: Value::Null,
            log_stream: None,
        });
        frames
    }

    #[test]
    fn expectation_is_the_independently_expected_custody() {
        let want = expected();
        assert_eq!(want["steps"], 2);
        let rows = want["receiver"]["rejected_actions"].as_object().unwrap();
        assert_eq!(rows.len(), 2, "exactly the two original expired requests");
        for (id, row) in rows {
            let deadline = row["request"]["params"]["action"]["deadline"]
                .as_u64()
                .unwrap();
            assert!(deadline <= 1, "{id}");
            assert_eq!(row["request"]["correlation_id"], json!(id));
        }
        assert_eq!(want["receiver"]["operations"].as_object().unwrap().len(), 3);
        check(&frames_of(&want), &want).unwrap();
        for (key, checkpoint) in want["checkpoints"].as_object().unwrap() {
            assert!(checkpoint["steps"].as_u64().unwrap() >= 1, "{key}");
        }
        // Live-control custody precedes nothing: the rows before the control already equal the final rows.
        let control = want["checkpoints"][format!("{}#1", "48".repeat(16))].clone();
        assert_eq!(
            control["receiver"]["rejected_actions"],
            want["receiver"]["rejected_actions"]
        );
        let first = want["checkpoints"][format!("{}#1", "40".repeat(16))].clone();
        assert!(
            first["receiver"]["rejected_actions"]
                .as_object()
                .unwrap()
                .is_empty()
        );
        // The live-deadline control sits between the wall-clock and the receiver epoch scales.
        assert!(
            want["live_deadline"].as_u64().unwrap() < want["router_wall_seconds"].as_u64().unwrap()
        );
    }

    #[test]
    fn wal_mutants_are_rejected() {
        let want = expected();
        let first = want["receiver"]["rejected_actions"]
            .as_object()
            .unwrap()
            .keys()
            .next()
            .unwrap()
            .clone();
        let control = "48".repeat(16);
        type Mutator = Box<dyn Fn(&mut Vec<Frame>, &str)>;
        fn at(f: &[Frame]) -> usize {
            f.len() - 1
        }
        let mutants: Vec<(&str, Mutator)> = vec![
            (
                "row missing",
                Box::new(|f, id| {
                    let n = at(f);
                    f[n].state["receiver"]["rejected_actions"]
                        .as_object_mut()
                        .unwrap()
                        .remove(id);
                }),
            ),
            (
                "live control custodied",
                Box::new({
                    let control = control.clone();
                    move |f, id| {
                        let n = at(f);
                        let mut row = f[n].state["receiver"]["rejected_actions"][id].clone();
                        row["request"]["correlation_id"] = json!(control);
                        row["request"]["params"]["action"]["deadline"] = json!(1_000_000_000u64);
                        f[n].state["receiver"]["rejected_actions"][&control] = row;
                    }
                }),
            ),
            (
                "accepted",
                Box::new(|f, id| {
                    let n = at(f);
                    f[n].state["receiver"]["rejected_actions"][id]["accept"]["accepted"] =
                        json!(true);
                }),
            ),
            (
                "grant-style code",
                Box::new(|f, id| {
                    let n = at(f);
                    f[n].state["receiver"]["rejected_actions"][id]["accept"]["error"]["code"] =
                        json!("permission_denied");
                }),
            ),
            (
                "swapped ids",
                Box::new(|f, id| {
                    let n = at(f);
                    let row = &mut f[n].state["receiver"]["rejected_actions"][id]["accept"];
                    let a = row["id"].clone();
                    row["id"] = row["correlation_id"].clone();
                    row["correlation_id"] = a;
                }),
            ),
            (
                "custodied deadline rewritten",
                Box::new(|f, id| {
                    let n = at(f);
                    f[n].state["receiver"]["rejected_actions"][id]["request"]["params"]["action"]
                        ["deadline"] = json!(1_000_000_000u64);
                }),
            ),
            (
                "custodied args rewritten",
                Box::new(|f, id| {
                    let n = at(f);
                    f[n].state["receiver"]["rejected_actions"][id]["request"]["params"]["action"]
                        ["args"] = json!({"different":true});
                }),
            ),
            (
                "empty message",
                Box::new(|f, id| {
                    let n = at(f);
                    f[n].state["receiver"]["rejected_actions"][id]["accept"]["error"]["message"] =
                        json!("");
                }),
            ),
            (
                "changed nonempty original message",
                Box::new(|f, id| {
                    let n = at(f);
                    f[n].state["receiver"]["rejected_actions"][id]["accept"]["error"]["message"] =
                        json!("different bounded text");
                }),
            ),
            (
                "outcome leaked into accept",
                Box::new(|f, id| {
                    let n = at(f);
                    f[n].state["receiver"]["rejected_actions"][id]["accept"]["outcome"] =
                        json!({"status":"expired"});
                }),
            ),
            (
                "retryable",
                Box::new(|f, id| {
                    let n = at(f);
                    f[n].state["receiver"]["rejected_actions"][id]["accept"]["error"]["retryable"] =
                        json!(true);
                }),
            ),
            (
                "dispatch prepared",
                Box::new(|f, _| {
                    let n = at(f);
                    f[n].state["dispatches"] = json!({"x":{}});
                }),
            ),
            (
                "dispatch order",
                Box::new(|f, _| {
                    let n = at(f);
                    f[n].state["dispatch_order"] = json!(["x"]);
                }),
            ),
            (
                "operation row leaked",
                Box::new(|f, id| {
                    let n = at(f);
                    let row = f[n].state["receiver"]["operations"]
                        .as_object()
                        .unwrap()
                        .values()
                        .next()
                        .unwrap()
                        .clone();
                    f[n].state["receiver"]["operations"][id] = row;
                }),
            ),
            (
                "audit leaked",
                Box::new(|f, _| {
                    let n = at(f);
                    f[n].state["receiver"]["audit"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"outcome":"queued"}));
                }),
            ),
            (
                "wake leaked",
                Box::new(|f, _| {
                    let n = at(f);
                    f[n].state["receiver"]["retired_wakes"] =
                        json!([{"kind":"runtime.manage_step"}]);
                }),
            ),
            (
                "pending",
                Box::new(|f, _| {
                    let n = at(f);
                    f[n].state["receiver"]["pending"] = json!(["x"]);
                }),
            ),
            (
                "router wake",
                Box::new(|f, _| {
                    let n = at(f);
                    f[n].state["router"]["queue"] = json!([[1, {}]]);
                }),
            ),
            (
                "journal action",
                Box::new(|f, _| f[0].journal["actions"] = json!([{"id":"x"}])),
            ),
            (
                "journal extra event",
                Box::new(|f, _| {
                    let e = f[0].journal["events"][0].clone();
                    f[0].journal["events"].as_array_mut().unwrap().push(e);
                }),
            ),
            (
                "count file",
                Box::new(|f, _| {
                    let n = at(f);
                    f[n].state["runtime"]["files"]["/data/count"] = json!("33");
                }),
            ),
            (
                "anchor missing",
                Box::new(|f, _| {
                    for x in f.iter_mut() {
                        x.state["clock_anchor"] = Value::Null;
                    }
                }),
            ),
            (
                "anchor not epoch zero",
                Box::new(|f, _| {
                    for x in f.iter_mut() {
                        x.state["clock_anchor"]["runtime_micros"] = json!(3);
                    }
                }),
            ),
            (
                "anchor moved",
                Box::new(|f, _| {
                    let n = at(f);
                    f[n].state["clock_anchor"]["boot_micros"] = json!(99);
                }),
            ),
            (
                "row altered between frames",
                Box::new(|f, id| {
                    let mut row = f[1].state["receiver"]["rejected_actions"][id].clone();
                    row["request"]["params"]["action"]["args"] = json!({"x":1});
                    f[0].state["receiver"]["rejected_actions"][id] = row;
                }),
            ),
            (
                "row disappears later",
                Box::new(|f, id| {
                    let row = f[2].state["receiver"]["rejected_actions"][id].clone();
                    f[0].state["receiver"]["rejected_actions"][id] = row;
                    f[1].state["receiver"]["rejected_actions"] = json!({});
                }),
            ),
        ];
        check(&frames_of(&want), &want).unwrap();
        for (name, mutate) in &mutants {
            let mut frames = frames_of(&want);
            mutate(&mut frames, &first);
            assert!(check(&frames, &want).is_err(), "mutant {name} accepted");
        }
    }

    #[test]
    fn checkpoints_accept_their_own_state_and_reject_early_or_missing_custody() {
        let want = expected();
        let checkpoints = want["checkpoints"].as_object().unwrap();
        assert_eq!(checkpoints.len(), 5);
        for (key, checkpoint) in checkpoints {
            check(&frames_of(checkpoint), checkpoint).unwrap_or_else(|e| panic!("{key}: {e}"));
        }
        let control = &checkpoints[&format!("{}#1", "48".repeat(16))];
        let rows = control["receiver"]["rejected_actions"].as_object().unwrap();
        assert_eq!(rows.len(), 2);
        // Rows must already exist before the live control...
        let mut missing = frames_of(control);
        for frame in &mut missing {
            if frame.state["receiver"]["rejected_actions"].is_object() {
                frame.state["receiver"]["rejected_actions"] = json!({});
            }
        }
        assert!(
            check(&missing, control).is_err(),
            "rows absent before the control"
        );
        // ...and the live control, run later, may not have been custodied before its own send.
        let mut early = frames_of(control);
        let mut live = rows.values().next().unwrap().clone();
        live["request"]["correlation_id"] = json!("48".repeat(16));
        live["request"]["params"]["action"]["deadline"] = json!(1_000_000_000u64);
        early.last_mut().unwrap().state["receiver"]["rejected_actions"]["48".repeat(16).as_str()] =
            live;
        assert!(check(&early, control).is_err(), "live control custodied");
        // The state before the first rejection has no custody; later states are not it.
        let initial = &checkpoints[&format!("{}#1", "40".repeat(16))];
        assert!(
            initial["receiver"]["rejected_actions"]
                .as_object()
                .unwrap()
                .is_empty()
        );
        assert!(check(&frames_of(control), initial).is_err());
        assert!(check(&frames_of(initial), control).is_err());
    }

    #[test]
    fn reply_contract_distinguishes_action_expiry_from_grant_expiry() {
        let want = expected();
        let frames = want["action_frames"].as_array().unwrap();
        let kinds: Vec<&str> = frames.iter().map(|f| f["kind"].as_str().unwrap()).collect();
        assert_eq!(
            kinds,
            [
                "expired",
                "retry",
                "expired",
                "conflict",
                "control",
                "foreign",
                "retry",
                "grant-expired",
                "grant-expired"
            ]
        );
        let action = json!({"id":"41".repeat(16),"coglet":"coglet:x","capability":"test.move","args":{},"deadline":0,"correlation_id":"42".repeat(16)});
        let request = json!({"correlation_id":"40".repeat(16),"method":"hub.actions","params":{"action":action}});
        let accept = json!({"id":action["id"],"correlation_id":action["correlation_id"],"accepted":false,
            "error":{"code":"deadline_exceeded","message":MESSAGE,"retryable":false}});
        let good =
            json!({"type":"reply","correlation_id":request["correlation_id"],"result":accept});
        check_reply("expired", &request, &good, None).unwrap();
        check_reply("retry", &request, &good, Some(&good)).unwrap();
        assert!(check_reply("retry", &request, &good, Some(&json!({}))).is_err());
        let mut bad = Vec::new();
        let edits: Vec<fn(&mut Value)> = vec![
            |r| r["result"]["accepted"] = json!(true),
            |r| r["result"]["id"] = json!("00".repeat(16)),
            |r| r["result"]["correlation_id"] = json!("00".repeat(16)),
            |r| r["result"]["error"]["code"] = json!("permission_denied"),
            |r| r["result"]["error"]["retryable"] = json!(true),
            |r| {
                r["result"]["error"]
                    .as_object_mut()
                    .unwrap()
                    .remove("message");
            },
            |r| r["result"]["outcome"] = json!({"status":"expired"}),
            |r| r["extra"] = json!(1),
            |r| r["correlation_id"] = json!("99".repeat(16)),
            |r| r["type"] = json!("error"),
        ];
        for edit in edits {
            let mut m = good.clone();
            edit(&mut m);
            bad.push(m);
        }
        for m in &bad {
            assert!(check_reply("expired", &request, m, None).is_err(), "{m}");
        }
        let err = |code: &str, retry: bool| {
            json!({"type":"error","correlation_id":request["correlation_id"],
            "error":{"code":code,"message":code,"retryable":retry}})
        };
        check_reply("control", &request, &err("unavailable", true), None).unwrap();
        check_reply("conflict", &request, &err("conflict", false), None).unwrap();
        check_reply("foreign", &request, &err("permission_denied", false), None).unwrap();
        check_reply(
            "grant-expired",
            &request,
            &err("permission_denied", false),
            None,
        )
        .unwrap();
        // Grant expiry/foreign must never look like the action-expired accept (or any other code).
        assert!(check_reply("grant-expired", &request, &good, None).is_err());
        assert!(
            check_reply(
                "grant-expired",
                &request,
                &err("deadline_exceeded", false),
                None
            )
            .is_err()
        );
        assert!(check_reply("foreign", &request, &err("deadline_exceeded", false), None).is_err());
        // A live-deadline control may not be rejected as expired or accepted/admitted.
        assert!(check_reply("control", &request, &good, None).is_err());
        assert!(check_reply("control", &request, &err("deadline_exceeded", false), None).is_err());
        assert!(check_reply("control", &request, &err("unavailable", false), None).is_err());
        assert!(check_reply("conflict", &request, &err("unavailable", true), None).is_err());
    }
}
