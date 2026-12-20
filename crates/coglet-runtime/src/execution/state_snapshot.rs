//! Read-only view of committed runtime state.
//!
//! `RuntimeService::state_snapshot` copies already-committed values out of the
//! service. It takes `&self`, never touches the WAL or any pending/staged
//! candidate, and is therefore safe to call repeatedly between commits.

use super::*;

/// Point-in-time copy of the committed runtime state.
///
/// Equality is structural, so two snapshots taken with no intervening commit
/// compare equal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateSnapshot {
    /// Committed guest filesystem: absolute path -> lowercase hex contents.
    pub files: BTreeMap<String, String>,
    /// Committed, not-yet-fired timer requests ordered by timer ID.
    pub pending_timers: Vec<Value>,
    /// Logical time (microseconds) of the last committed runtime boundary.
    pub runtime_time: u64,
}

impl RuntimeService {
    /// Committed files, pending timers and runtime time. Read-only: does not
    /// mutate state, the WAL, or the clock, and ignores staged boundary input
    /// that has not yet been committed by a step.
    pub fn state_snapshot(&self) -> StateSnapshot {
        let runtime = &self.state.runtime;
        StateSnapshot {
            files: runtime.files.files().clone(),
            pending_timers: runtime.pending_timers.values().cloned().collect(),
            runtime_time: runtime.time,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> Value {
        let cases: Value =
            serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
        cases
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "no-effects")
            .unwrap()["steps"][0]["send"]
            .clone()
    }

    fn wal_bytes(path: &Path) -> Vec<u8> {
        std::fs::read(path).unwrap()
    }

    #[test]
    fn state_snapshot_reports_committed_files_and_timer_without_mutation() {
        let setup = setup();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.wal");
        let mut service = RuntimeService::open(&path, &setup, 16).unwrap();

        // Freshly opened: initial files, no timers, time 0.
        let opened = service.state_snapshot();
        assert_eq!(opened.runtime_time, 0);
        assert!(opened.pending_timers.is_empty());
        assert_eq!(
            opened.files.get("/data/count").map(String::as_str),
            Some("30")
        );

        // Commit one step that writes a file and arms a timer.
        let timer_id = "7".repeat(32);
        let mut script = setup["guest_script"].clone();
        script["calls"] = json!([
            {"op":"timer","argument":{"id":timer_id,"at":900_000},"result":0}
        ]);
        script["writes"] = json!({"/data/snap": hex::encode("hello")});
        let mut event = setup["inputs"]["events"][0].clone();
        event["seq"] = json!(0);
        event["correlation_id"] = json!("8".repeat(32));
        service.enqueue(event).unwrap();
        let mut context = setup["inputs"].clone();
        context["boundary"] = json!([]);
        let result = service
            .run_next(&context, &mut MockEngine::new(script))
            .unwrap()
            .unwrap();
        assert_eq!(result["journal"]["status"], "committed");

        let wal_after_commit = wal_bytes(&path);
        let first = service.state_snapshot();
        assert_eq!(
            first.files.get("/data/snap").map(String::as_str),
            Some(hex::encode("hello").as_str())
        );
        assert_eq!(
            first.files.get("/data/count").map(String::as_str),
            Some("30")
        );
        assert_eq!(first.pending_timers.len(), 1);
        assert_eq!(first.pending_timers[0]["id"], json!(timer_id));
        assert_eq!(first.pending_timers[0]["at"], json!(900_000));
        assert_eq!(first.runtime_time, service.state.runtime.time);
        assert_eq!(first.runtime_time, setup["inputs"]["logical_time"]);

        // Reading is idempotent and leaves the WAL byte-identical.
        let second = service.state_snapshot();
        assert_eq!(first, second);
        assert_eq!(wal_bytes(&path), wal_after_commit);

        // It also agrees with what a fresh reopen of the same WAL recovers.
        drop(service);
        let reopened = RuntimeService::open(&path, &setup, 16).unwrap();
        assert_eq!(reopened.state_snapshot(), first);
        assert_eq!(wal_bytes(&path), wal_after_commit);
    }
}
