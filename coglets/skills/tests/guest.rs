//! Native behaviour of the guest entry over a transactional in-memory host.
mod support;

use coglet_guest_rust::Context;
use coglet_skills::{ReadOnlySkillStore, SkillStore, SkillsEngine, SkillsIn, TOMBSTONE_BYTES};
use coglet_skills_guest::{
    CURSOR, Cursor, INBOX, MAX_BATCH, MAX_REPLIES_BYTES, MAX_SKIPPED, REPLIES, WasiFsStore,
};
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
    assert_eq!(steps.iter().map(|s| s.ok).collect::<Vec<_>>(), [true; 7]);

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

    let mixed = steps[6].replies();
    assert_eq!(output(&mixed[0], "Deprecated")["path"], "web/keep");
    for (reply, reason) in mixed[1..5]
        .iter()
        .zip(["version", "Nope", "pack_id", "exceeds"])
    {
        let got = output(reply, "Rejected")["reason"].as_str().unwrap();
        assert!(got.contains(reason), "{got}");
    }
    // Nothing is left active: quarantined `git/pr`, removed `web/old`, deprecated `web/keep`.
    assert_eq!(output(&mixed[5], "Summary")["total_active"], 0);
    let cursor: Cursor = serde_json::from_slice(&steps[6].files[CURSOR]).unwrap();
    assert_eq!(cursor.byte_cursor, steps[6].files[INBOX].len() as u64);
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
fn committed_wakes_are_noops() {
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
}

fn summary() -> Value {
    json!({"version":1,"command":"Summary"})
}

fn replies(files: &Files) -> Vec<Value> {
    let doc: Value = serde_json::from_slice(&files[REPLIES]).unwrap();
    doc["replies"].as_array().unwrap().clone()
}

fn cursor(files: &Files) -> Cursor {
    serde_json::from_slice(&files[CURSOR]).unwrap()
}

#[test]
fn rows_whose_wakes_were_lost_are_reported_and_the_delivered_one_runs() {
    let mut files = initial_files();
    let lost = MAX_SKIPPED as u64 + 3;
    let wakes: Vec<Value> = (0..=lost)
        .map(|n| inbox_row(&mut files, n, summary()))
        .collect();
    let out = native_step(files, &wakes[lost as usize..], 0, 1_000_000);
    assert!(out.ok);
    assert_eq!(cursor(&out.files).next_index, lost + 1);
    let replies = replies(&out.files);
    assert_eq!(replies.len(), MAX_SKIPPED + 2);
    for (n, reply) in replies[..MAX_SKIPPED].iter().enumerate() {
        assert_eq!(reply["inbox_id"], format!("{n:032x}"));
        assert!(output(reply, "Rejected")["reason"].is_string());
    }
    assert!(output(&replies[MAX_SKIPPED], "Summary").is_object());
    let rest = output(&replies[MAX_SKIPPED + 1], "Rejected")["reason"]
        .as_str()
        .unwrap();
    assert!(rest.starts_with("3 more rows"), "{rest}");
}

#[test]
fn a_backlog_past_the_byte_bound_names_the_wake_it_could_not_run() {
    let mut files = initial_files();
    let wakes = dense_backlog(&mut files);
    let [.., delivered, later] = wakes.as_slice() else {
        unreachable!()
    };
    let first = native_step(files, std::slice::from_ref(delivered), 0, 1_000_000);
    assert!(first.ok);
    let reached = cursor(&first.files).next_index;
    assert!(reached > 0 && reached < DENSE_ROWS - 2, "{reached}");
    let replied = replies(&first.files);
    let own = replied
        .iter()
        .find(|r| r["inbox_id"] == delivered["payload"]["id"])
        .expect("the delivered wake is answered");
    assert!(output(own, "Rejected")["reason"].is_string());
    // Progress is committed, so the next wake reaches its own row.
    let second = native_step(first.files, std::slice::from_ref(later), 1, 2_000_000);
    assert!(second.ok);
    assert_eq!(cursor(&second.files).next_index, DENSE_ROWS);
    let replied = replies(&second.files);
    assert!(
        replied
            .iter()
            .any(|r| r["inbox_id"] == later["payload"]["id"]
                && r["outputs"][0]["Summary"].is_object())
    );
}

#[test]
fn a_tick_with_nothing_to_report_keeps_the_previous_replies() {
    let mut files = initial_files();
    let wake = inbox_row(&mut files, 0, summary());
    let first = native_step(files, &[wake], 0, 1_000_000);
    let timer = json!({"source":SOURCE,"seq":100,"logical_time":2_000_000,"kind":"runtime.timer",
        "payload":{"id":"stale","at":2_000_000},"correlation_id":"stale"});
    let second = native_step(first.files.clone(), &[timer], 1, 2_000_000);
    assert!(second.ok);
    assert_eq!(second.files[REPLIES], first.files[REPLIES]);
}

#[test]
fn extreme_durations_do_not_overflow_the_average() {
    let mut files = initial_files();
    let outcome = |call_seq: u64| {
        json!({"version":1,"command":{"RecordOutcome":{"path":"git/pr","revision":1,"episode":1,
            "call_seq":call_seq,"success":true,"aborted":false,"score_permille":0,
            "duration_ms":u64::MAX,"error_kind":null,"step":call_seq}}})
    };
    let wakes: Vec<Value> = [envelope(&factory_put()), outcome(1), outcome(2)]
        .into_iter()
        .enumerate()
        .map(|(n, c)| inbox_row(&mut files, n as u64, c))
        .collect();
    let out = native_step(files, &wakes, 0, 1_000_000);
    assert!(out.ok);
    let stats: Value = serde_json::from_slice(&out.files["/data/stats/git/pr.json"]).unwrap();
    assert_eq!(stats["avg_duration_ms"], u64::MAX);
}

#[test]
fn a_lost_maintenance_timer_is_replaced_once_well_overdue() {
    let mut files = Files::new();
    let mut timers = vec![];
    // Armed at 1 s for 61 s; that timer never arrives.
    for (n, seconds) in [1, 100, 122].into_iter().enumerate() {
        let wake = inbox_row(&mut files, n as u64, summary());
        let out = native_step(files, &[wake], n as u64, seconds * 1_000_000);
        assert!(out.ok);
        files = out.files;
        timers.push(out.timers);
    }
    assert_eq!(timers[0].len(), 1);
    assert!(timers[1].is_empty());
    assert_eq!(timers[2][0].1, 182_000_000);
    assert_ne!(timers[2][0].0, timers[0][0].0);
}

#[test]
fn sender_chosen_values_cannot_abort_maintenance_or_overflow_meta() {
    let mut files = Files::new();
    let commands = [
        json!({"version":1,"command":{"RecordQueryBatch":{"deltas":[
            {"search_hits":["../x"],"reads":["local/a/b"],"miss":null}]}}}),
        json!({"version":1,"command":{"BootSync":{"rev":"r".repeat(32 * 1024)}}}),
    ];
    let wakes: Vec<Value> = commands
        .into_iter()
        .enumerate()
        .map(|(n, c)| inbox_row(&mut files, n as u64, c))
        .collect();
    let out = native_step(files, &wakes, 0, 1_000_000);
    assert!(out.ok);
    let doc: Value = serde_json::from_slice(&out.files[REPLIES]).unwrap();
    assert!(output(&doc["replies"][1], "Rejected")["reason"].is_string());
    let (id, at) = out.timers[0].clone();
    let timer = json!({"source":SOURCE,"seq":100,"logical_time":at,"kind":"runtime.timer",
        "payload":{"id":id,"at":at},"correlation_id":id});
    assert!(native_step(out.files, &[timer], 1, at).ok);
}

fn timer_wake(id: &str, at: u64) -> Value {
    json!({"source":SOURCE,"seq":100,"logical_time":at,"kind":"runtime.timer",
        "payload":{"id":id,"at":at},"correlation_id":id})
}

fn misses() -> Value {
    let delta = json!({"search_hits":[],"reads":[],"miss":"no such thing"});
    json!({"version":1,"command":{"RecordQueryBatch":{"deltas":[delta, delta, delta]}}})
}

#[test]
fn truncation_drops_reads_before_one_time_proposals() {
    let mut files = initial_files();
    let put = |record| {
        envelope(&SkillsIn::PutSkill {
            record,
            expected_revision: None,
        })
    };
    // 40 near-duplicates: 780 pairs, a whole tick's proposal budget.
    let mut commands: Vec<Value> = (0..40)
        .map(|i| {
            put(record(
                &format!("dup/s{i:02}"),
                "alpha beta gamma delta epsilon zeta",
            ))
        })
        .collect();
    let mut big = record("web/big", "large");
    // Six bytes each in JSON, so each `Read` reply is near the record ceiling.
    big.inline_payload = Some("\u{1}".repeat(2400));
    commands.push(put(big));
    let wakes: Vec<Value> = commands
        .into_iter()
        .enumerate()
        .map(|(n, c)| inbox_row(&mut files, n as u64, c))
        .collect();
    let mut armed = None;
    for (step, batch) in wakes.chunks(MAX_BATCH).enumerate() {
        let out = native_step(files, batch, step as u64, 1_000_000);
        assert!(out.ok);
        armed = armed.or(out.timers.first().cloned());
        files = out.files;
    }
    let (id, at) = armed.expect("an armed timer");
    let read = json!({"version":1,"command":{"Read":{"path":"web/big"}}});
    let mut batch: Vec<Value> = (0..MAX_BATCH as u64 - 1)
        .map(|n| inbox_row(&mut files, wakes.len() as u64 + n, read.clone()))
        .collect();
    batch.push(timer_wake(&id, at));
    let out = native_step(files, &batch, 3, at);
    assert!(out.ok);
    assert!(out.files[REPLIES].len() <= MAX_REPLIES_BYTES);
    let replies = replies(&out.files);
    let tick = replies.iter().find(|r| r["timer_id"] == id).expect("tick");
    assert!(tick.get("truncated").is_none());
    assert!(tick["outputs"].as_array().unwrap().len() > 500);
    assert!(replies.iter().any(|r| r["truncated"] == true));
}

#[test]
fn an_overdue_timer_runs_before_a_command_in_its_batch() {
    let mut files = Files::new();
    let wake = inbox_row(&mut files, 0, misses());
    let first = native_step(files, &[wake], 0, 1_000_000);
    let (id, _) = first.timers[0].clone();
    let mut files = first.files;
    let wake = inbox_row(&mut files, 1, summary());
    let late = 500_000_000;
    let out = native_step(files, &[wake, timer_wake(&id, late)], 1, late);
    assert!(out.ok);
    assert!(output(&replies(&out.files)[0], "GapDetected").is_object());
}

/// What a checkpoint with `forget` does: drops the first `gone` rows and renumbers the rest.
fn forget(files: &mut Files, gone: usize) {
    let mut kept = Vec::new();
    let rows = files[INBOX]
        .split(|b| *b == b'\n')
        .filter(|r| !r.is_empty());
    for (index, row) in rows.skip(gone).enumerate() {
        let mut row: Value = serde_json::from_slice(row).unwrap();
        row["index"] = json!(index);
        kept.extend(serde_json::to_vec(&row).unwrap());
        kept.push(b'\n');
    }
    files.insert(INBOX.into(), kept);
}

#[test]
fn a_forgetting_checkpoint_restarts_the_cursor() {
    // Rows left after the trim: none (the old offset is past the end), fewer than were read, or
    // enough that a row ends exactly at the old offset.
    for unread in [0, 1, 3] {
        let mut files = initial_files();
        let read: Vec<Value> = (0..2)
            .map(|n| inbox_row(&mut files, n, summary()))
            .collect();
        let first = native_step(files, &read, 0, 1_000_000);
        assert!(first.ok);
        let mut files = first.files;
        let mut wakes: Vec<Value> = (2..2 + unread)
            .map(|n| inbox_row(&mut files, n, summary()))
            .collect();
        forget(&mut files, 2);
        for (index, wake) in wakes.iter_mut().enumerate() {
            wake["payload"]["index"] = json!(index);
        }
        let tick = native_step(files, &[timer_wake("stale", 2_000_000)], 1, 2_000_000);
        assert!(tick.ok, "{unread}");
        let mut files = tick.files;
        // With nothing queued, the next command is the first row of the rewritten inbox.
        if wakes.is_empty() {
            let mut wake = inbox_row(&mut files, 2, summary());
            forget(&mut files, 0);
            wake["payload"]["index"] = json!(0);
            wakes.push(wake);
        }
        let out = native_step(files, &wakes, 2, 3_000_000);
        assert!(out.ok, "{unread}");
        let replied = replies(&out.files);
        assert_eq!(replied.len(), wakes.len(), "{replied:?}");
        for (reply, wake) in replied.iter().zip(&wakes) {
            assert_eq!(reply["inbox_id"], wake["payload"]["id"]);
            assert!(output(reply, "Summary").is_object());
        }
        let after = cursor(&out.files);
        assert_eq!(after.next_index, wakes.len() as u64);
        assert_eq!(after.byte_cursor, out.files[INBOX].len() as u64);
    }
}

#[test]
fn a_maximum_length_sender_keeps_the_cursor() {
    // The longest `source-id` the schema allows.
    let sender = format!("surface:{}", "f".repeat(64));
    let widen = |files: &mut Files| {
        let mut wide = Vec::new();
        for row in files[INBOX]
            .split(|b| *b == b'\n')
            .filter(|r| !r.is_empty())
        {
            let mut row: Value = serde_json::from_slice(row).unwrap();
            row["sender"] = json!(sender);
            row["event"]["source"] = json!(sender);
            wide.extend(serde_json::to_vec(&row).unwrap());
            wide.push(b'\n');
        }
        files.insert(INBOX.into(), wide);
    };
    let mut files = initial_files();
    let wakes: Vec<Value> = (0..2)
        .map(|n| inbox_row(&mut files, n, summary()))
        .collect();
    widen(&mut files);
    let first = native_step(files, &wakes, 0, 1_000_000);
    assert!(first.ok);
    assert_eq!(cursor(&first.files).last_id, wakes[1]["payload"]["id"]);
    let mut files = first.files;
    let wake = inbox_row(&mut files, 2, summary());
    widen(&mut files);
    let second = native_step(files, std::slice::from_ref(&wake), 1, 2_000_000);
    assert!(second.ok);
    let replied = replies(&second.files);
    assert_eq!(replied.len(), 1, "{replied:?}");
    assert_eq!(replied[0]["inbox_id"], wake["payload"]["id"]);
    assert!(output(&replied[0], "Summary").is_object());
}

#[test]
fn an_oversized_last_row_keeps_the_cursor() {
    let mut files = initial_files();
    let big = json!({"version":1,"command":"x".repeat(70 * 1024)});
    let wake = inbox_row(&mut files, 0, big);
    let first = native_step(files, &[wake], 0, 1_000_000);
    assert!(first.ok);
    let mut files = first.files;
    let wake = inbox_row(&mut files, 1, summary());
    let second = native_step(files, &[wake], 1, 2_000_000);
    assert!(second.ok);
    assert_eq!(replies(&second.files).len(), 1);
    assert!(output(&replies(&second.files)[0], "Summary").is_object());
}
