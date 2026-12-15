//! Independently reopened durable-state oracle. Expected maps are produced by the
//! Python generator (`generate_router2_manage_cases.py`); no wire reply and no
//! in-process runtime accessor is trusted. Read-only: no migration or repair.
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;
type Error = Box<dyn std::error::Error + Send + Sync>;

pub fn verify(wal: &Path, expected: &Value) -> Result<(), Error> {
    // Read the ORIGINAL bytes, never production recovery (which truncates tails).
    let raw = std::fs::read(wal)?;
    let state = read_wal(&raw)?;
    check(&state, expected)
}

fn read_wal(mut raw: &[u8]) -> Result<Value, Error> {
    let mut previous = Value::Null;
    let mut state = None;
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
        previous = json!(expected_hash);
        state = Some(transaction.get("state").ok_or("missing WAL state")?.clone());
    }
    state.ok_or_else(|| "empty WAL".into())
}

/// Bound denial contents independently of subset reply matching in the harness.
/// A private read/status value in error.message or extra fields cannot pass.
pub fn check_denial(reply: &Value) -> Result<(), Error> {
    if reply["type"] != "error" {
        return Ok(());
    }
    let code = reply["error"]["code"].as_str().ok_or("error code")?;
    if !matches!(code, "permission_denied" | "conflict" | "invalid_argument") {
        return Err("unexpected manage denial code".into());
    }
    let expected = json!({"type":"error", "correlation_id":reply["correlation_id"],
        "error":{"code":code,"message":code,"retryable":false}});
    if reply != &expected {
        return Err(format!("non-canonical or disclosing denial: {reply}").into());
    }
    Ok(())
}

fn object<'a>(value: &'a Value, what: &str) -> Result<&'a Map<String, Value>, Error> {
    value
        .as_object()
        .ok_or_else(|| format!("{what} is not an object").into())
}

/// Exact comparison against the Python expectation. Every file (code, data and
/// logs), the receipt ledger, the audit trail and staged boundary changes must
/// match, so both an unexpected effect and a missing effect are rejected.
pub fn check(state: &Value, expected: &Value) -> Result<(), Error> {
    if let Some(flags) = expected.get("managed_flags")
        && (state["managed"]["running"] != flags["running"]
            || state["managed"]["paused"] != flags["paused"])
    {
        return Err("managed running/paused state differs".into());
    }
    if state["runtime"]["files"] != expected["base_files"] {
        return Err("committed base files differ (staged overlay cannot hide corruption)".into());
    }
    if state["staged_boundary"].is_object()
        != expected["has_staged_boundary"]
            .as_bool()
            .ok_or("expected staged boundary")?
    {
        return Err("unexpected/missing staged boundary".into());
    }
    if state["receiver"] != expected["receiver"] {
        return Err(format!("full receiver custody differs: {}", state["receiver"]).into());
    }
    let runtime = state
        .pointer("/staged_boundary/runtime")
        .unwrap_or(&state["runtime"]);
    if runtime["files"] != expected["files"] {
        return Err(format!(
            "committed files differ: got {} expected {}",
            runtime["files"], expected["files"]
        )
        .into());
    }
    if let Some(queue) = expected.get("router_queue")
        && (&state["router"]["queue"] != queue
            || state["router"]["next_ordinal"] != expected["router_next_ordinal"])
    {
        return Err(format!(
            "original inbox wake queue/ordinal differs: actual {} expected queue {} ordinal {}",
            state["router"], queue, expected["router_next_ordinal"]
        )
        .into());
    }
    let receiver = &state["receiver"];
    let operations = object(&receiver["operations"], "receiver.operations")?;
    let wanted = object(&expected["operations"], "expected.operations")?;
    if operations.keys().ne(wanted.keys()) {
        return Err(format!(
            "operation ledger differs: got {:?} expected {:?}",
            operations.keys().collect::<Vec<_>>(),
            wanted.keys().collect::<Vec<_>>()
        )
        .into());
    }
    for (id, want) in wanted {
        let got = &operations[id];
        let scope = &got["scope"];
        if got["receipt"] != want["receipt"]
            || scope["actor"] != want["scope"]["actor"]
            || scope["ticket"] != want["scope"]["ticket"]
            || scope["method"] != want["scope"]["method"]
            || got["request"]["params"] != want["params"]
        {
            return Err(format!("operation {id} differs: {got}").into());
        }
    }
    if receiver["pending"] != json!([]) || expected["pending"] != json!([]) {
        return Err("unexpected pending receiver work".into());
    }
    let audit = receiver["audit"].as_array().ok_or("receiver.audit")?;
    let want_audit = expected["audit"].as_array().ok_or("expected.audit")?;
    if audit.len() != want_audit.len() {
        return Err(format!("audit length {} != {}", audit.len(), want_audit.len()).into());
    }
    for (got, want) in audit.iter().zip(want_audit) {
        for (key, value) in object(want, "expected audit")? {
            if &got[key] != value {
                return Err(format!("audit field {key} differs: {got} vs {want}").into());
            }
        }
    }
    let changes = state
        .pointer("/staged_boundary/changes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let want_changes = expected["changes"].as_array().ok_or("expected.changes")?;
    if changes.len() != want_changes.len() {
        return Err(format!("staged changes {} != {}", changes.len(), want_changes.len()).into());
    }
    for (got, want) in changes.iter().zip(want_changes) {
        for (key, value) in object(want, "expected change")? {
            if &got[key] != value {
                return Err(format!("change field {key} differs: {got} vs {want}").into());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case(name: &str) -> Value {
        let all: Value =
            serde_json::from_str(include_str!("router2-manage-expected.json")).unwrap();
        all["cases"][name].clone()
    }

    /// Build a WAL-shaped state from an expectation (the generator's own maps).
    fn state_of(expected: &Value) -> Value {
        let staged = if expected["has_staged_boundary"] == true {
            json!({"runtime":{"files":expected["files"]},"changes":expected["changes"]})
        } else {
            Value::Null
        };
        json!({"runtime":{"files":expected["base_files"]},"staged_boundary":staged,
            "managed":expected["managed_flags"],
            "receiver":expected["receiver"], "router":{"queue":expected["router_queue"],"next_ordinal":expected["router_next_ordinal"]}})
    }

    #[test]
    fn step_guard_oracle_requires_running_unpaused_state() {
        let want = case("manage-step-requires-pause");
        let state = state_of(&want);
        check(&state, &want).unwrap();
        for (field, value) in [("running", json!(false)), ("paused", json!(true))] {
            let mut bad = state.clone();
            bad["managed"][field] = value;
            assert!(check(&bad, &want).is_err());
        }
        let mut bad = state;
        bad["receiver"]["active_step"] = json!("leaked step");
        assert!(check(&bad, &want).is_err());
    }

    #[test]
    fn inbox_oracle_rejects_message_and_wake_corruption() {
        let want = case("manage-inbox-durable-dedup");
        let original = state_of(&want);
        check(&original, &want).unwrap();
        let mut mutants = Vec::new();
        let mut changed = original.clone();
        changed["receiver"]["messages"] = json!({});
        mutants.push(changed);
        let mut changed = original.clone();
        changed["router"]["queue"] = json!([]);
        mutants.push(changed);
        let mut changed = original.clone();
        changed["router"]["queue"][0][1]["payload"]["index"] = json!(1);
        mutants.push(changed);
        let mut changed = original.clone();
        let duplicate = changed["router"]["queue"][0].clone();
        changed["router"]["queue"]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        mutants.push(changed);
        let mut changed = original.clone();
        changed["router"]["next_ordinal"] = json!(3);
        mutants.push(changed);
        let mut changed = original;
        changed["staged_boundary"]["runtime"]["files"]["/data/inbox.jsonl"] = json!("00");
        mutants.push(changed);
        for mutant in mutants {
            assert!(check(&mutant, &want).is_err());
        }
    }

    #[test]
    fn accepts_exact_baseline_and_applied_states() {
        let (base, applied) = (
            case("manage-read-scoped-allowed"),
            case("manage-write-applied-retry"),
        );
        check(&state_of(&base), &base).unwrap();
        check(&state_of(&applied), &applied).unwrap();
    }

    #[test]
    fn mutation_control_distinguishes_applied_from_baseline() {
        // A denied request that leaked an applied effect, or a missing applied
        // effect, must each be rejected.
        let (base, applied) = (
            case("manage-read-scoped-allowed"),
            case("manage-write-applied-retry"),
        );
        assert!(check(&state_of(&applied), &base).is_err());
        assert!(check(&state_of(&base), &applied).is_err());
    }

    #[test]
    fn rejects_committed_corruption() {
        let want = case("manage-write-applied-retry");
        let first = |s: &Value| {
            s["receiver"]["operations"]
                .as_object()
                .unwrap()
                .keys()
                .next()
                .unwrap()
                .clone()
        };
        let mutants: Vec<Box<dyn Fn(&mut Value)>> = vec![
            Box::new(|s| s["runtime"]["files"]["/data/test.txt"] = json!("00")),
            Box::new(|s| s["receiver"]["messages"]["unexpected"] = json!("leaked")),
            Box::new(|s| s["receiver"]["active_step"] = json!("01")),
            Box::new(|s| s["receiver"]["retired_wakes"] = json!(["leaked"])),
            Box::new(move |s| {
                let id = first(s);
                s["receiver"]["operations"][id.as_str()]["request"]["target"] = json!("other");
            }),
            Box::new(move |s| {
                let id = first(s);
                s["receiver"]["operations"][id.as_str()]["intent"] = json!("00".repeat(32));
            }),
            Box::new(|s| s["staged_boundary"]["runtime"]["files"]["/data/test.txt"] = json!("00")),
            Box::new(|s| s["staged_boundary"]["runtime"]["files"]["/data/extra"] = json!("00")),
            Box::new(|s| {
                s["staged_boundary"]["runtime"]["files"]
                    .as_object_mut()
                    .unwrap()
                    .remove("/data/test.txt");
            }),
            Box::new(|s| s["receiver"]["pending"] = json!(["queued"])),
            Box::new(|s| s["receiver"]["audit"][1]["outcome"] = json!("failed")),
            Box::new(|s| s["receiver"]["audit"][1]["after_hash"] = json!("00".repeat(32))),
            Box::new(|s| {
                s["receiver"]["audit"].as_array_mut().unwrap().pop();
            }),
            Box::new(move |s| {
                let id = first(s);
                s["receiver"]["operations"][id.as_str()]["receipt"]["state"] = json!("queued");
            }),
            Box::new(|s| s["receiver"]["operations"]["ff"] = json!({})),
            Box::new(|s| s["staged_boundary"]["changes"][0]["after"] = json!("00")),
            Box::new(|s| s["staged_boundary"]["changes"] = json!([])),
        ];
        for (index, mutate) in mutants.iter().enumerate() {
            let mut state = state_of(&want);
            mutate(&mut state);
            assert!(check(&state, &want).is_err(), "mutant {index} accepted");
        }
    }

    #[test]
    fn strict_reader_refuses_partial_corrupt_and_reordered_wal_without_repair() {
        let dir = tempfile::tempdir().unwrap();
        let wal = dir.path().join("evidence.wal");
        let want = case("manage-read-scoped-allowed");
        let state = state_of(&want);
        {
            let mut store = coglet_runtime::DurableStore::open(&wal).unwrap();
            store.commit(&state, None).unwrap();
            store.commit(&state, None).unwrap();
        }
        let raw = std::fs::read(&wal).unwrap();
        assert_eq!(read_wal(&raw).unwrap(), state);
        verify(&wal, &want).unwrap();
        assert_eq!(std::fs::read(&wal).unwrap(), raw);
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
            assert!(verify(&wal, &want).is_err());
            assert_eq!(
                std::fs::read(&wal).unwrap(),
                mutant,
                "oracle repaired original evidence"
            );
        }
    }

    #[test]
    fn denial_oracle_rejects_message_and_extra_field_disclosures() {
        let good = json!({"type":"error","correlation_id":"01".repeat(16),
            "error":{"code":"permission_denied","message":"permission_denied","retryable":false}});
        check_denial(&good).unwrap();
        let mut leak = good.clone();
        leak["error"]["message"] = json!("original private bytes");
        assert!(check_denial(&leak).is_err());
        let mut leak = good;
        leak["result"] = json!({"text":"original"});
        assert!(check_denial(&leak).is_err());
    }

    #[test]
    fn typed_method_refusal_is_bounded_and_never_unavailable() {
        let good = json!({"type":"error","correlation_id":"01".repeat(16),
            "error":{"code":"invalid_argument","message":"invalid_argument","retryable":false}});
        check_denial(&good).unwrap();
        for (field, value) in [
            ("message", json!("private payload")),
            ("retryable", json!(true)),
            ("details", json!({"private":"payload"})),
            ("code", json!("unavailable")),
        ] {
            let mut bad = good.clone();
            bad["error"][field] = value;
            assert!(check_denial(&bad).is_err());
        }
    }

    #[test]
    fn missing_wal_is_refused() {
        assert!(
            verify(
                Path::new("/no/such/wal"),
                &case("manage-read-scoped-allowed")
            )
            .is_err()
        );
    }
}
