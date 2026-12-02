//! Independently reopened durable-state oracle. Expected maps are produced by the
//! Python generator (`generate_router2_manage_cases.py`); no wire reply and no
//! in-process runtime accessor is trusted. Read-only: no migration or repair.
use coglet_runtime::DurableStore;
use serde_json::{Map, Value, json};
use std::path::Path;
type Error = Box<dyn std::error::Error + Send + Sync>;

pub fn verify(wal: &Path, expected: &Value) -> Result<(), Error> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let store = loop {
        match DurableStore::open(wal) {
            Ok(store) => break store,
            Err(error)
                if error.starts_with("WAL already owned:")
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => return Err(error.into()),
        }
    };
    let state = store.state().ok_or("missing committed WAL state")?;
    if let Ok(path) = std::env::var("COGLET_MANAGE_DUMP") {
        std::fs::write(path, serde_json::to_vec_pretty(state)?)?;
    }
    check(state, expected)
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
        let ops: Map<String, Value> = expected["operations"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(id, op)| {
                (
                    id.clone(),
                    json!({"receipt":op["receipt"],"scope":op["scope"],"request":{"params":op["params"]}}),
                )
            })
            .collect();
        json!({"runtime":{"files":expected["files"]},"staged_boundary":{"runtime":{"files":expected["files"]},"changes":expected["changes"]},
            "receiver":{"operations":ops,"pending":[],"audit":expected["audit"]}})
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
