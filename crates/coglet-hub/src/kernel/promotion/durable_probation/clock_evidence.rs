//! Original final-writer clock comparison, never a replacement observation.
//! Captured only on refusal; persisted by the existing fence after reserved ack.
use serde::Serialize;

#[derive(Serialize)]
pub(super) struct ClockEvidence {
    supervisor_boot: String,
    supervisor_millis: String,
    producer_boot: String,
    producer_millis: String,
    reducer_boot: String,
    reducer_last_now: String,
    health_timeout_ms: String,
    eligibility_micros: Option<String>,
    age_ms: Option<String>,
    producer_epoch_mismatch: bool,
    reducer_epoch_mismatch: bool,
    supervisor_regressed: bool,
    producer_in_future: bool,
    health_expired: bool,
}

impl ClockEvidence {
    pub(super) fn set_eligibility_micros(&mut self, elapsed: u128) {
        self.eligibility_micros = Some(elapsed.to_string());
    }

    pub(super) fn capture(
        boot: &str,
        now: u64,
        producer_boot: &str,
        producer_millis: u64,
        reducer_boot: &str,
        last_now: u64,
        timeout: u64,
    ) -> Self {
        let age = now.checked_sub(producer_millis);
        Self {
            supervisor_boot: boot.into(),
            supervisor_millis: now.to_string(),
            producer_boot: producer_boot.into(),
            producer_millis: producer_millis.to_string(),
            reducer_boot: reducer_boot.into(),
            reducer_last_now: last_now.to_string(),
            health_timeout_ms: timeout.to_string(),
            eligibility_micros: None,
            age_ms: age.map(|v| v.to_string()),
            producer_epoch_mismatch: producer_boot != boot,
            reducer_epoch_mismatch: reducer_boot != boot,
            supervisor_regressed: now < last_now,
            producer_in_future: age.is_none(),
            health_expired: age.is_some_and(|age| age >= timeout),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn original_comparison_distinguishes_equality_future_epoch_and_regression() {
        let value = |boot, now, peer_boot, peer, reducer, last| {
            serde_json::to_value(ClockEvidence::capture(
                boot, now, peer_boot, peer, reducer, last, 100,
            ))
            .unwrap()
        };
        let before = value("boot", 1099, "boot", 1000, "boot", 1099);
        assert_eq!(before["age_ms"], "99");
        assert_eq!(before["health_expired"], false);
        let equal = value("boot", 1100, "boot", 1000, "boot", 1100);
        assert_eq!(equal["age_ms"], "100");
        assert_eq!(equal["health_expired"], true);
        assert_eq!(equal["supervisor_millis"], "1100");
        assert_eq!(equal["producer_millis"], "1000");
        assert_eq!(equal["health_timeout_ms"], "100");
        let future = value("boot", 999, "boot", 1000, "boot", 999);
        assert_eq!(future["age_ms"], json!(null));
        assert_eq!(future["producer_in_future"], true);
        assert_eq!(future["health_expired"], false);
        let epochs = value("boot", 1100, "peer", 1000, "old", 1101);
        for field in [
            "producer_epoch_mismatch",
            "reducer_epoch_mismatch",
            "supervisor_regressed",
        ] {
            assert_eq!(epochs[field], true, "{field}");
        }
    }
}
