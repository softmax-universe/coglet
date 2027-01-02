use super::*;
use coglet_kinds::step::Effect;
use state::{ActivePatch, PatchStatus};

fn sample(at_us: u64) -> TurnRecord {
    TurnRecord {
        at_us,
        outcome: "done".into(),
        ms: 123,
        ..Default::default()
    }
}

#[test]
fn empty_stale_and_populated_metrics() {
    let mut obs = Default::default();
    let empty = AuditDigest::recent(&obs, 100, 10);
    assert_eq!(empty.coverage, observer::Coverage::Missing);
    assert!(empty.available_point(0, 0).is_none());
    obs.push_back(sample(1));
    let stale = AuditDigest::recent(&obs, 100, 10);
    assert_eq!(stale.coverage, observer::Coverage::Stale);
    assert!(stale.available_point(0, 0).is_none());
    obs.push_back(sample(95));
    obs.push_back(sample(200)); // future samples do not establish coverage
    let digest = AuditDigest::recent(&obs, 100, 10);
    let point = digest.available_point(0, 0).unwrap();
    assert_eq!(
        (point.turns, point.success_pct, point.p50_ms),
        (1, 100, 123)
    );
    let old = serde_json::to_value(point).unwrap();
    assert_eq!(
        serde_json::from_value::<state::MetricPoint>(old).unwrap(),
        point
    );
}

#[test]
fn unavailable_answers_never_claim_healthy() {
    let settings = tests::test_settings();
    for stale in [false, true] {
        for question in ["fix that", "why slow", "any failures", "health"] {
            let mut st = State::default();
            if stale {
                st.push_observation(sample(1));
            }
            let mut cx = Cx::at(2_000_000_000);
            optimizer::answer_question(
                &settings,
                &mut st,
                &mut cx,
                &settings.parent,
                "q",
                question,
            );
            let text = cx
                .effects
                .iter()
                .find_map(|e| match e {
                    Effect::Send(s) if s.kind == "helper.answer" => s.body["text"].as_str(),
                    _ => None,
                })
                .unwrap();
            assert!(text.contains("Telemetry unavailable"));
            assert!(!text.contains("0ms"));
            assert!(!text.contains("No recent tool failures"));
            assert!(st.scheduled_cards.is_empty());
            assert!(st.recent_journal.back().unwrap().metrics.is_none());
        }
    }
}

#[test]
fn empty_periodic_audits_coalesce_but_retain_heartbeat_and_recover() {
    let opt = CogentOpt {
        settings: tests::test_settings(),
        native_snapshot: None,
    };
    let mut st = State::default();
    let interval = opt.settings.audit_interval_us;
    let heartbeat = opt.settings.heartbeat_interval_us;
    for n in 1..=20 {
        let mut cx = Cx::at(n * interval);
        opt.handle(&mut st, Input::Timer("audit".into()), &mut cx)
            .unwrap();
        assert!(cx.effects.iter().any(|e| matches!(e, Effect::Timer { .. })));
    }
    assert_eq!(st.recent_journal.len(), 1);
    assert!(st.metrics_history.is_empty());
    let after_heartbeat = interval + heartbeat;
    let mut cx = Cx::at(after_heartbeat);
    opt.handle(&mut st, Input::Timer("audit".into()), &mut cx)
        .unwrap();
    assert_eq!(st.recent_journal.len(), 2);
    st.push_observation(sample(after_heartbeat));
    opt.handle(&mut st, Input::Timer("audit".into()), &mut cx)
        .unwrap();
    assert_eq!(st.metrics_history.len(), 1);
    assert!(
        st.recent_journal
            .back()
            .unwrap()
            .summary
            .contains("100% success")
    );
    let mut cx = Cx::at(after_heartbeat + 3 * interval);
    opt.handle(&mut st, Input::Timer("audit".into()), &mut cx)
        .unwrap();
    assert!(st.recent_journal.back().unwrap().summary.contains("Stale"));
    assert!(st.recent_journal.back().unwrap().metrics.is_none());
}

#[test]
fn verification_requires_independent_post_ack_sample_window() {
    let settings = tests::test_settings();
    let mut st = State::default();
    let applied = 10_000_000;
    st.active_patches.insert(
        "child".into(),
        ActivePatch {
            target: "child".into(),
            previous_revision: "r1".into(),
            new_revision: "r2".into(),
            summary: "test".into(),
            status: PatchStatus::Applied,
            applied_at_us: applied,
            cooldown_until_us: 0,
            set_tag: Some("set:1".into()),
            baseline: None,
        },
    );
    let mut cx = Cx::at(applied + 1_000_000);
    patcher::on_outcome(&mut st, &mut cx, "set:1", Ok(serde_json::json!({})));
    let ack = cx.now;
    st.push_observation(sample(applied));
    let point = state::MetricPoint::default();
    let mut cx = Cx::at(ack + settings.verify_window_us * 2);
    patcher::verify_patches(&settings, &mut st, &mut cx, point);
    assert_eq!(st.active_patches["child"].status, PatchStatus::Applied);
    st.push_observation(sample(ack + 1));
    patcher::verify_patches(&settings, &mut st, &mut cx, point);
    assert_eq!(st.active_patches["child"].status, PatchStatus::Applied);
    st.push_observation(sample(cx.now));
    let fresh_now = cx.now;
    cx.now += settings.audit_interval_us * 3;
    patcher::verify_patches(&settings, &mut st, &mut cx, point);
    assert_eq!(st.active_patches["child"].status, PatchStatus::Applied);
    cx.now = fresh_now;
    patcher::verify_patches(&settings, &mut st, &mut cx, point);
    assert_eq!(st.active_patches["child"].status, PatchStatus::Verified);
    assert_eq!(st.recent_journal.back().unwrap().metrics.unwrap().turns, 2);
}

#[test]
fn populated_queries_report_measured_metrics() {
    let settings = tests::test_settings();
    let mut st = State::default();
    st.push_observation(sample(1_000_000));
    let mut cx = Cx::at(2_000_000);
    optimizer::answer_question(
        &settings,
        &mut st,
        &mut cx,
        &settings.parent,
        "q",
        "latency",
    );
    let text = cx
        .effects
        .iter()
        .find_map(|e| match e {
            Effect::Send(s) if s.kind == "helper.answer" => s.body["text"].as_str(),
            _ => None,
        })
        .unwrap();
    assert!(text.contains("p50 123ms"));
    assert_eq!(st.recent_journal.back().unwrap().metrics.unwrap().turns, 1);
}

#[test]
fn high_p50_needs_three_turns_above_three_seconds() {
    let find = |turns: u32, p50_ms: u64| {
        let digest = AuditDigest {
            turns,
            p50_ms,
            p95_ms: 6_000,
            p50_prep_ms: 1_500,
            ..Default::default()
        };
        optimizer::diagnose(&digest)
    };
    let findings = find(3, 3_001);
    assert_eq!(findings.len(), 1);
    let f = &findings[0];
    assert_eq!(f.dedup_key, "cogent-opt:coglet:high-turn-p50");
    assert_eq!((f.lane.as_str(), f.axis.as_str()), ("coglet", "latency"));
    assert_eq!(f.title, "Reduce turn latency (p50 > 3000ms)");
    assert_eq!(
        f.summary,
        "p50 3001ms, p95 6000ms, p50 prep 1500ms over 3 turns"
    );
    assert!(find(2, 4_775).is_empty());
    assert!(find(3, 3_000).is_empty());
}
