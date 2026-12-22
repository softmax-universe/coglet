//! Native behaviour of the guest entry over a transactional in-memory host.
mod support;

use coglet_guest_rust::{Context, HostError};
use coglet_skills::{ReadOnlySkillStore, SkillStore, SkillsEngine, TOMBSTONE_BYTES};
use coglet_skills_guest::{CURSOR, Cursor, INBOX, WasiFsStore, wake};
use coglet_skills_host::SnapshotSkillsView;
use serde_json::{Value, json};
use support::*;

fn output<'a>(reply: &'a Value, kind: &str) -> &'a Value {
    reply["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|o| o.get(kind))
        .unwrap_or_else(|| panic!("no {kind} in {reply}"))
}

#[test]
fn scenario_covers_sync_admission_health_override_timer_and_rollback() {
    let steps = drive(native_step);
    assert_eq!(
        steps.iter().map(|s| s.ok).collect::<Vec<_>>(),
        [true, true, true, true, true, true, false]
    );

    let sync = steps[0].replies();
    assert_eq!(output(&sync[0], "Synced")["rev"], "r1");
    assert_eq!(output(&sync[1], "Synced")["rev"], "r2");
    assert_eq!(sync[2]["outputs"], json!([]));
    assert!(output(&sync[3], "Rejected")["reason"].is_string());
    assert_eq!(output(&sync[4], "Read")["record"]["path"], "web/keep");
    // Armed once, `maintenance_interval_ms` after the step's time, in microseconds.
    assert_eq!(steps[0].timers.len(), 1);
    assert_eq!(steps[0].timers[0].1, 61_000_000);

    let admitted = steps[1].replies();
    assert_eq!(output(&admitted[0], "Put")["path"], "git/pr");
    assert_eq!(output(&admitted[1], "Summary")["total_active"], 3);
    assert_eq!(
        output(&admitted[2], "SearchResult")[0]["entry"]["path"],
        "git/pr"
    );
    assert_eq!(output(&admitted[3], "Read")["record"]["path"], "git/pr");
    assert!(!steps[1].files.contains_key("/data/stats/git/pr.json"));

    let stats: Value = serde_json::from_slice(&steps[2].files["/data/stats/git/pr.json"]).unwrap();
    assert_eq!(stats["search_hits"], 1);
    assert_eq!(stats["read_count"], 1);
    assert_eq!(steps[2].timers.len(), 1, "a non-empty corpus re-arms");

    let degraded = steps[3].replies();
    assert_eq!(
        output(&degraded[2], "RepairSuggested")["path"],
        "git/pr",
        "{degraded:?}"
    );
    assert_eq!(degraded[2]["alarms"][0]["severity"], "Warning");
    let quarantined = steps[4].replies();
    assert_eq!(quarantined[2]["alarms"][0]["severity"], "Critical");
    assert!(output(&quarantined[3], "Rejected")["reason"].is_string());

    let local = steps[5].replies();
    assert_eq!(
        output(&local[1], "Read")["record"]["path"],
        "local/web/keep"
    );
    assert_eq!(output(&local[3], "Read")["record"]["path"], "web/keep");

    // Only the host's inbox append differs after the refused batch.
    assert_eq!(steps[6].files, steps[6].before);
    // The packaged base is never written.
    for (path, bytes) in initial_files() {
        if path.starts_with("/code/") {
            assert_eq!(steps[5].files[&path], bytes, "{path}");
        }
    }

    // A read-only host view of the committed snapshot answers like the guest did.
    let snapshot = coglet_runtime::Snapshot::new(
        steps[5]
            .files
            .iter()
            .map(|(p, b)| (p.clone(), hex::encode(b)))
            .collect(),
    )
    .unwrap();
    let mut view = SnapshotSkillsView::from_runtime_snapshot(&snapshot);
    assert_eq!(
        serde_json::to_value(view.read("web/keep").unwrap().0).unwrap(),
        *output(&local[3], "Read")
    );
    assert_eq!(
        serde_json::to_value(view.summary().unwrap().0).unwrap(),
        *output(&local[4], "Summary")
    );
}

#[test]
fn remove_writes_a_tombstone_that_masks_the_base() {
    let mut host = Mem {
        files: initial_files(),
        timers: vec![],
    };
    let mut ctx = Context::new(&mut host, 0, 0, SEED);
    let mut store = WasiFsStore::new(&mut ctx);
    assert!(store.get("skills/web/keep.json").unwrap().is_some());
    store.remove("skills/web/keep.json").unwrap();
    assert_eq!(store.get("skills/web/keep.json").unwrap(), None);
    assert!(SkillsEngine::new().read(&mut store, "web/keep").is_err());
    assert!(store.put("packs/../../inbox.jsonl", b"x").is_err());
    assert_eq!(host.files["/data/skills/web/keep.json"], TOMBSTONE_BYTES);
}

#[test]
fn committed_wakes_are_noops_and_gaps_conflict() {
    let mut files = initial_files();
    let first = inbox_row(&mut files, 0, json!({"version":1,"command":"Summary"}));
    let out = native_step(files, std::slice::from_ref(&first), 0, 1_000_000);
    assert!(out.ok);
    let cursor: Cursor = serde_json::from_slice(&out.files[CURSOR]).unwrap();
    assert_eq!(cursor.next_index, 1);
    assert_eq!(cursor.byte_cursor, out.files[INBOX].len() as u64);
    let again = native_step(out.files.clone(), &[first], 1, 2_000_000);
    assert!(again.ok);
    assert_eq!(again.files, out.files);

    let mut files = out.files;
    inbox_row(&mut files, 1, json!({"version":1,"command":"Summary"}));
    let third = inbox_row(&mut files, 2, json!({"version":1,"command":"Summary"}));
    let mut host = Mem {
        files,
        timers: vec![],
    };
    let event = profile(&third).deserialized().unwrap();
    assert_eq!(
        wake(&mut Context::new(&mut host, 2, 3_000_000, SEED), &[event]),
        Err(HostError::Conflict)
    );
}
