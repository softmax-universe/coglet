//! Independently inspect actual retained native observations after the measured
//! polling path; diagnostic I/O must not consume or extend a probation deadline.
use super::{Duration, Kernel, ProbationSupervisor, SupervisionDecision};
use serde_json::{Value, json};

/// Missing the original supervisor timeout must fail before window expiry even
/// when the next actual native sample is fresh and enabled. Real time is used;
/// this is not an exact-millisecond equality or synthetic clock proof.
pub(super) async fn missed_observation(
    kernel: &Kernel,
    supervisor: &ProbationSupervisor,
    db: &rusqlite::Connection,
    operation: &str,
) {
    tokio::time::sleep(Duration::from_millis(110)).await;
    let decision = kernel.check_promotion_probation(supervisor).await.unwrap();
    assert!(
        matches!(decision, SupervisionDecision::RollbackRequired(_)),
        "{decision:?}"
    );
    let (reason, snapshot, health): (String, Vec<u8>, Vec<u8>) = db.query_row(
        "SELECT json_extract(a.record,'$.reason'),h.snapshot,h.health FROM promotion_probation_history h JOIN audit a ON json_extract(a.record,'$.operation_id')=h.operation AND json_extract(a.record,'$.method')='operator.promotion_probation' WHERE h.operation=?1 ORDER BY h.sequence DESC,a.id DESC LIMIT 1",
        [operation], |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(reason, "probation_limit");
    let snapshot: Value = serde_json::from_slice(&snapshot).unwrap();
    let health: Value = serde_json::from_slice(&health).unwrap();
    let reducer = &snapshot["reducer"];
    let decimal = |v: &Value| v.as_str().unwrap().parse::<u64>().unwrap();
    let elapsed = decimal(&reducer["last_now"]) - decimal(&reducer["started_at"]);
    assert!(
        (100..1000).contains(&elapsed),
        "timeout before unchanged window expiry: {snapshot}"
    );
    assert_eq!(reducer["limits"]["health_timeout_ms"], 100);
    assert_eq!(reducer["limits"]["window_ms"], 1000);
    let clock = &health["result"]["clock"];
    assert_eq!(clock["supervisor_boot"], reducer["epoch"]);
    let age = decimal(&reducer["last_now"]) - clock["continuous_millis"].as_u64().unwrap();
    assert!(
        age < 100,
        "the new producer observation itself is fresh: {health}"
    );
    assert_eq!(health["result"]["output_lease_state"], "enabled");
    assert_eq!(health["result"]["lifecycle"], "running");
    assert_eq!(health["result"]["attempt_fence"], "clear");
    assert_eq!(health["result"]["counters"]["failed"], 0);
    assert_eq!(health["result"]["counters"]["budget_exceeded"], 0);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM promotion_lkg_snapshots WHERE operation=?1",
            [operation],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    if let Some(root) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        let root = std::path::PathBuf::from(root).join("gridbot-missed-observation");
        std::fs::create_dir_all(&root).unwrap();
        super::write(
            &root.join("timeout.json"),
            &json!({"operation":operation,"reason":reason,
            "elapsed_ms":elapsed,"sample_age_ms":age,"snapshot":snapshot,"health":health,
            "limitation":"real timeout overrun before window expiry; exact millisecond equality not claimed"}),
        );
    }
    eprintln!(
        "native supervisor missed timeout at {elapsed}ms before 1000ms window; fresh enabled sample age {age}ms cannot rescue it"
    );
}

pub(super) fn retain_refusal(db: &rusqlite::Connection, operation: &str) {
    // Terminal-only diagnostics: no I/O in a measured healthy observation path.
    let mut query = db.prepare("SELECT decision,snapshot,health FROM promotion_probation_history WHERE operation=?1 ORDER BY sequence").unwrap();
    let rows: Vec<Value> = query
        .query_map([operation], |r| {
            let snapshot: Option<Vec<u8>> = r.get(1)?;
            let health: Option<Vec<u8>> = r.get(2)?;
            Ok(json!({"decision":r.get::<_,String>(0)?,
            "snapshot":snapshot.map(|v|serde_json::from_slice::<Value>(&v).unwrap()),
            "health":health.map(|v|serde_json::from_slice::<Value>(&v).unwrap())}))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let mut query = db
        .prepare(
            "SELECT record FROM audit WHERE json_extract(record,'$.operation_id')=?1 ORDER BY id",
        )
        .unwrap();
    let audit: Vec<Value> = query
        .query_map([operation], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|r| serde_json::from_str(&r.unwrap()).unwrap())
        .collect();
    eprintln!(
        "native probation terminal refusal: last={:?}; audit={:?}",
        rows.last(),
        audit.last()
    );
    if let Some(root) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        std::fs::create_dir_all(&root).unwrap();
        super::write(
            &std::path::PathBuf::from(root).join("probation-refused.json"),
            &json!({"operation":operation,"history":rows,"audit":audit}),
        );
    }
}

pub(super) fn healthy_history(
    db: &rusqlite::Connection,
    operation: &str,
    expected_commits: u64,
) -> Vec<Value> {
    let mut query = db.prepare("SELECT decision,snapshot,health FROM promotion_probation_history WHERE operation=?1 ORDER BY sequence").unwrap();
    let history: Vec<Value> = query
        .query_map([operation], |r| {
            let snapshot: Option<Vec<u8>> = r.get(1)?;
            let health: Option<Vec<u8>> = r.get(2)?;
            Ok(json!({"decision":r.get::<_, String>(0)?,
            "snapshot":snapshot.map(|v|serde_json::from_slice::<Value>(&v).unwrap()),
            "health":health.map(|v|serde_json::from_slice::<Value>(&v).unwrap())}))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(history.first().unwrap()["decision"], "observing");
    assert_eq!(history.last().unwrap()["decision"], "stable");
    let decimal = |v: &Value| v.as_str().unwrap().parse::<u64>().unwrap();
    let start = decimal(&history[0]["snapshot"]["reducer"]["started_at"]);
    let mut previous = start;
    let mut max_gap = 0;
    let mut max_age = 0;
    let mut sequence = 0;
    let producer = &history[0]["health"]["result"]["producer_instance"];
    let mut previous_committed = 0;
    for row in &history {
        let reducer = &row["snapshot"]["reducer"];
        let sample = &row["health"]["result"];
        let water = &row["snapshot"]["water"];
        assert_eq!(sample["target"], reducer["coglet"]);
        assert_eq!(
            sample["generation"].as_u64().unwrap(),
            decimal(&reducer["generation"])
        );
        assert_eq!(sample["commit"], reducer["commit"]);
        assert_eq!(sample["producer_instance"], *producer);
        assert_eq!(water["producer"], *producer);
        let next_sequence = sample["observation_sequence"].as_u64().unwrap();
        assert!(next_sequence > sequence);
        assert_eq!(decimal(&water["sequence"]), next_sequence);
        sequence = next_sequence;
        let committed = sample["counters"]["committed"].as_u64().unwrap();
        assert!(committed >= previous_committed && committed <= expected_commits);
        assert_eq!(sample["counters"]["attempted"], committed);
        assert_eq!(decimal(&water["attempted"]), committed);
        assert_eq!(decimal(&water["committed"]), committed);
        previous_committed = committed;
        for field in ["failed", "budget_exceeded"] {
            assert_eq!(
                sample["counters"][field], 0,
                "actual native healthy observations must retain zero failures"
            );
            assert_eq!(decimal(&water[field]), 0);
        }
        assert_eq!(sample["lifecycle"], "running");
        assert_eq!(sample["output_lease_state"], "enabled");
        assert_eq!(sample["attempt_fence"], "clear");
        assert_eq!(sample["code_pending"], false);
        assert_eq!(reducer["last_sample"]["healthy"], true);
        assert_eq!(
            decimal(&reducer["last_sample"]["at"]),
            decimal(&reducer["last_now"])
        );
        assert_eq!(reducer["limits"]["window_ms"], 1000);
        assert_eq!(reducer["limits"]["health_interval_ms"], 10);
        assert_eq!(reducer["limits"]["health_timeout_ms"], 100);
        let now = decimal(&reducer["last_now"]);
        let clock = &row["health"]["result"]["clock"];
        assert_eq!(clock["supervisor_boot"], reducer["epoch"]);
        let age = now
            .checked_sub(clock["continuous_millis"].as_u64().unwrap())
            .unwrap();
        let gap = now.checked_sub(previous).unwrap();
        assert!(
            gap < 100 && age < 100,
            "original deadline never relaxed: {row}"
        );
        max_gap = max_gap.max(gap);
        max_age = max_age.max(age);
        previous = now;
    }
    assert!(previous.checked_sub(start).unwrap() >= 1000);
    assert_eq!(history[0]["health"]["result"]["counters"]["committed"], 0);
    assert_eq!(previous_committed, expected_commits);
    eprintln!(
        "authentic native LKG: {} current observations, max gap {max_gap}ms, max age {max_age}ms, full window {}ms",
        history.len(),
        previous - start
    );
    history
}
