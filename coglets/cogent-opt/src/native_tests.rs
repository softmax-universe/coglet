use super::*;
use coglet_kinds::step::{Coglet, Cx, Effect, Input, Message};
use serde_json::json;

const INTERVAL: u64 = 300_000_000;
fn settings() -> Settings {
    serde_json::from_value(
        json!({"parent":"/user/test/cogent/main", "athena_helper":"/user/test/helper"}),
    )
    .unwrap()
}
fn native(seq: u64) -> serde_json::Value {
    json!({"seq":seq,"type":"turn_log","route":"chat","outcome":"ok","ms":90,"prep_ms":10,"cogent":"default","steps":[{"tool":"search","error":null,"ms":30}],"app_version":"1.2.3","extension_version":"1.0"})
}
fn bytes(v: serde_json::Value) -> Vec<u8> {
    format!("{v}\n").into_bytes()
}
#[test]
fn native_schema_mapping_replay_and_persisted_cursor() {
    let mut st = State::default();
    ingest(&mut st, Some(&bytes(native(1))), 100);
    assert_eq!(st.observations[0].outcome, "done");
    assert_eq!(st.observations[0].ms, 90);
    assert_eq!(st.observations[0].prep_ms, 10);
    assert_eq!(
        crate::observer::AuditDigest::recent(&st.observations, 100, INTERVAL).success_pct,
        100
    );
    let mut st: State = serde_json::from_slice(&serde_json::to_vec(&st).unwrap()).unwrap();
    ingest(&mut st, Some(&bytes(native(1))), 200);
    assert_eq!(st.observations.len(), 1);
    assert_eq!(st.native.ingested_at_us, Some(100));
    ingest(&mut st, Some(&bytes(native(4))), 300);
    assert_eq!(st.native.sequence_gaps, 2);
    assert_eq!(st.native.accepted, 2);
}
#[test]
fn absent_stale_and_invalid_streams_do_not_seed_metrics() {
    let mut st = State::default();
    ingest(&mut st, None, 100);
    assert!(!st.native.stream_present);
    assert!(st.observations.is_empty());
    for change in [
        json!({"prompt":"private"}),
        json!({"route":"https://private"}),
        json!({"outcome":"done"}),
        json!({"prep_ms":100}),
        json!({"app_version":"bad"}),
    ] {
        let mut v = native(1);
        v.as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        ingest(&mut st, Some(&bytes(v)), 100);
    }
    assert!(st.observations.is_empty());
    // Re-reading the same invalid tail on another wake must not inflate counts.
    let mut invalid = native(1);
    invalid["prompt"] = json!("private");
    for _ in 0..2 {
        ingest(&mut st, Some(&bytes(invalid.clone())), 100);
        assert_eq!(st.native.rejected, 1);
    }
    ingest(&mut st, Some(&bytes(native(1))), 100);
    assert_eq!(
        crate::observer::AuditDigest::recent(&st.observations, 2 * INTERVAL + 101, INTERVAL).turns,
        0
    );
    ingest(&mut st, None, 2 * INTERVAL + 101);
    assert!(!st.native.stream_present);
    assert_eq!(st.native.cursor, 1);
}
fn message(from: &str, body: serde_json::Value) -> Input {
    Input::Message(Message {
        from: from.into(),
        from_id: "coglet:test".into(),
        kind: "cogent_opt.audit_summary".into(),
        body,
    })
}
#[test]
fn authorized_summary_journal_readback_rejects_wrong_sender_owner_and_schema() {
    let opt = crate::CogentOpt {
        settings: settings(),
        native_snapshot: None,
    };
    let body = json!({"owner":opt.settings.parent,"seq":1,"measured_turns":0,"covered_sources":0,"unavailable_metrics":["turn_age","prompt_bytes"],"patches_verified":0,"patches_unverified":0,"scheduled_receipts":0});
    let mut st = State::default();
    let mut cx = Cx::at(100);
    opt.handle(&mut st, message("/user/other", body.clone()), &mut cx)
        .unwrap();
    let mut wrong = body.clone();
    wrong["owner"] = json!("/user/other");
    opt.handle(&mut st, message(&opt.settings.parent, wrong), &mut cx)
        .unwrap();
    let mut wrong = body.clone();
    wrong["raw"] = json!("private");
    opt.handle(&mut st, message(&opt.settings.parent, wrong), &mut cx)
        .unwrap();
    assert!(st.recent_journal.is_empty());
    opt.handle(
        &mut st,
        message(&opt.settings.parent, body.clone()),
        &mut cx,
    )
    .unwrap();
    opt.handle(&mut st, message(&opt.settings.parent, body), &mut cx)
        .unwrap();
    assert_eq!(st.recent_journal.len(), 1);
    let entry = cx
        .effects
        .iter()
        .find_map(|e| match e {
            Effect::Log(s) => serde_json::from_str::<GrowthEntry>(s).ok(),
            _ => None,
        })
        .unwrap();
    assert_eq!(entry, st.recent_journal[0]);
    assert!(entry.summary.contains("Measured turns=0 sources=0"));
    assert!(entry.summary.contains("scheduled_receipts=0"));
}

#[test]
fn direct_events_cannot_spoof_router_summary_or_observation() {
    let opt = crate::CogentOpt {
        settings: settings(),
        native_snapshot: None,
    };
    let mut st = State::default();
    let mut cx = Cx::at(100);
    for kind in ["cogent_opt.observe", "cogent_opt.audit_summary"] {
        opt.handle(
            &mut st,
            Input::Event {
                kind: kind.into(),
                payload: json!({"from":opt.settings.parent,"owner":opt.settings.parent,"seq":1}),
            },
            &mut cx,
        )
        .unwrap();
    }
    assert!(st.observations.is_empty());
    assert!(st.recent_journal.is_empty());
}

#[test]
fn open_reads_host_mount_and_stale_patch_baseline_is_absent() {
    let config = serde_json::to_vec(&settings()).unwrap();
    let log = bytes(native(1));
    let opt = crate::CogentOpt::open(&mut |path| {
        Ok(match path {
            crate::state::SETTINGS_PATH => Some(config.clone()),
            PATH => Some(log.clone()),
            _ => None,
        })
    })
    .unwrap();
    let mut st = State::default();
    let mut cx = Cx::at(100);
    opt.handle(
        &mut st,
        Input::Event {
            kind: "wake".into(),
            payload: json!({}),
        },
        &mut cx,
    )
    .unwrap();
    assert_eq!(st.observations.len(), 1);
    assert_eq!(st.native.cursor, 1);
    let mut cx = Cx::at(2 * INTERVAL + 101);
    let mut settings = settings();
    settings.allowed_targets = vec!["coglet:child".into()];
    let opt = crate::CogentOpt {
        settings,
        native_snapshot: Some(log),
    };
    opt.handle(
        &mut st,
        Input::Message(Message {
            from: opt.settings.parent.clone(),
            from_id: "coglet:sender".into(),
            kind: "cogent_opt.patch".into(),
            body: json!({"target":"coglet:child","revision":"r2","summary":"test"}),
        }),
        &mut cx,
    )
    .unwrap();
    assert_eq!(st.pending_reads.len(), 1);
    assert!(st.pending_reads.values().next().unwrap().baseline.is_none());
}

#[test]
fn native_coverage_coalesces_and_reports_staleness() {
    let heartbeat = crate::state::DEFAULT_HEARTBEAT_INTERVAL_US;
    let mut st = State::default();
    let mut cx = Cx::at(100);
    coverage(&mut st, &mut cx, INTERVAL, heartbeat);
    assert!(st.recent_journal.is_empty());
    ingest(&mut st, Some(&bytes(native(1))), 100);
    coverage(&mut st, &mut cx, INTERVAL, heartbeat);
    coverage(&mut st, &mut cx, INTERVAL, heartbeat);
    assert_eq!(st.recent_journal.len(), 1);
    assert!(st.recent_journal[0].summary.contains("ingest_fresh=true"));
    let mut cx = Cx::at(2 * INTERVAL + 101);
    coverage(&mut st, &mut cx, INTERVAL, heartbeat);
    assert_eq!(st.recent_journal.len(), 2);
    assert!(st.recent_journal[1].summary.contains("ingest_fresh=false"));
    // Still suppressed before 24h heartbeat elapses.
    let mut cx = Cx::at(14 * INTERVAL + 101);
    coverage(&mut st, &mut cx, INTERVAL, heartbeat);
    assert_eq!(st.recent_journal.len(), 2);
    // Emits once heartbeat interval elapses.
    let mut cx = Cx::at(2 * INTERVAL + heartbeat + 101);
    coverage(&mut st, &mut cx, INTERVAL, heartbeat);
    assert_eq!(st.recent_journal.len(), 3);
}

#[test]
fn native_ingest_accepts_null_and_omitted_extension_version() {
    let mut st = State::default();
    let mut with_null = native(1);
    with_null["extension_version"] = serde_json::Value::Null;
    let mut omitted = native(2);
    omitted.as_object_mut().unwrap().remove("extension_version");
    let mut payload = bytes(with_null);
    payload.extend_from_slice(&bytes(omitted));
    ingest(&mut st, Some(&payload), 500);
    assert_eq!(st.native.accepted, 2);
    assert_eq!(st.native.rejected, 0);
    assert_eq!(st.observations.len(), 2);
}

#[test]
fn native_cogent_sync_feeds_late_count_and_coverage() {
    let heartbeat = crate::state::DEFAULT_HEARTBEAT_INTERVAL_US;
    let mut st = State::default();
    let mut cx = Cx::at(100);
    // Legacy records omit the field.
    ingest(&mut st, Some(&bytes(native(1))), 100);
    coverage(&mut st, &mut cx, INTERVAL, heartbeat);
    assert_eq!(st.observations[0].cogent_sync, None);
    assert!(st.recent_journal[0].summary.ends_with(",cogent_sync"));
    let mut late = native(2);
    late["cogent_sync"] = json!("late");
    ingest(&mut st, Some(&bytes(late)), 100);
    coverage(&mut st, &mut cx, INTERVAL, heartbeat);
    assert_eq!(st.native.rejected, 0);
    assert_eq!(st.observations[1].cogent_sync.as_deref(), Some("late"));
    assert_eq!(
        crate::observer::AuditDigest::recent(&st.observations, 100, INTERVAL).cogent_late,
        1
    );
    assert!(st.recent_journal[1].summary.ends_with(",heard_shape"));
    let mut invalid = native(3);
    invalid["cogent_sync"] = json!("Not A Code");
    ingest(&mut st, Some(&bytes(invalid)), 100);
    assert_eq!(st.native.rejected, 1);
    assert_eq!(st.observations.len(), 2);
}
