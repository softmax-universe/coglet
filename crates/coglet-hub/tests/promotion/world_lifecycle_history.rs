//! Independently inspect actual retained native observations after the measured
//! polling path; diagnostic I/O must not consume or extend a probation deadline.
use serde_json::{Value, json};
pub(super) fn healthy_history(db: &rusqlite::Connection, operation: &str) -> Vec<Value> {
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
    for row in &history {
        let reducer = &row["snapshot"]["reducer"];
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
    eprintln!(
        "authentic native LKG: {} current observations, max gap {max_gap}ms, max age {max_age}ms, full window {}ms",
        history.len(),
        previous - start
    );
    history
}
