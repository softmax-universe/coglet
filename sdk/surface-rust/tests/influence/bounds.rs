use super::cand;
use coglet_surface_rust::influence::*;

#[test]
fn record_exhaustion_rolls_back_including_eviction_and_prunes_only_unscored() {
    let fill = |score: bool| {
        let mut ledger = Ledger::new();
        for episode in 1..=MAX_EPISODES as u64 {
            let batch: Vec<_> = (0..8)
                .map(|n| cand(&format!("r{:04}", (episode - 1) * 8 + n), 1))
                .collect();
            ledger.serve(episode, &batch).unwrap();
            if score {
                for c in &batch {
                    ledger.record_outcome(episode, &c.id, 1, 100).unwrap();
                }
            }
        }
        ledger
    };
    // Every record scored: a 2049th record would also evict episode 1; neither may happen.
    let mut ledger = fill(true);
    assert_eq!(ledger.tracked_records(), MAX_TRACKED_RECORDS);
    assert_eq!(ledger.retained_episodes(), MAX_EPISODES);
    let full = ledger.encode().unwrap();
    assert_eq!(
        ledger.serve(257, &[cand("one-too-many", 1)]),
        Err(InfluenceError::Limit("records"))
    );
    assert_eq!(ledger.encode().unwrap(), full);
    assert_eq!(ledger.evicted_through(), 0);
    assert_eq!(ledger.last_episode(), MAX_EPISODES as u64);
    // Known records still serve, evicting the oldest episode.
    ledger.serve(257, &[cand("r0000", 1)]).unwrap();
    assert_eq!(ledger.evicted_through(), 1);
    assert_eq!(ledger.retained_episodes(), MAX_EPISODES);
    assert_eq!(ledger.tracked_records(), MAX_TRACKED_RECORDS);
    // Never scored: the evicted episode's records are pruned so the ledger cannot wedge.
    let mut ledger = fill(false);
    ledger.serve(257, &[cand("fresh", 1)]).unwrap();
    assert_eq!(ledger.evicted_through(), 1);
    assert_eq!(ledger.tracked_records(), MAX_TRACKED_RECORDS - 8 + 1);
    assert_eq!(ledger.weight_ppm("fresh", 1), 0);
    let bytes = ledger.encode().unwrap();
    assert_eq!(Ledger::decode(&bytes).unwrap(), ledger);
}

#[test]
fn bounded_history_evicts_without_permitting_replay_double_count() {
    let mut ledger = Ledger::new();
    ledger.serve(1, &[cand("a", 1)]).unwrap();
    assert_eq!(
        ledger.record_outcome(1, "a", 1, 1000),
        Ok(Feedback::Applied)
    );
    let weight = ledger.weight_ppm("a", 1);
    for episode in 2..=(MAX_EPISODES as u64 + 40) {
        ledger.serve(episode, &[cand("a", 1)]).unwrap();
        assert!(ledger.retained_episodes() <= MAX_EPISODES);
    }
    assert_eq!(ledger.evicted_through(), 40);
    // The folded weight survives eviction; the evicted episode can neither be replayed
    // as feedback (duplicate or not) nor re-served.
    assert_eq!(ledger.weight_ppm("a", 1), weight);
    assert_eq!(
        ledger.record_outcome(1, "a", 1, 1000),
        Err(InfluenceError::Evicted)
    );
    assert_eq!(
        ledger.record_outcome(40, "a", 1, 1000),
        Err(InfluenceError::Evicted)
    );
    assert_eq!(
        ledger.serve(1, &[cand("a", 1)]),
        Err(InfluenceError::EpisodeOrder)
    );
    assert_eq!(ledger.weight_ppm("a", 1), weight);
    // The oldest retained episode still takes feedback.
    assert_eq!(
        ledger.record_outcome(41, "a", 1, 1000),
        Ok(Feedback::Applied)
    );
    // Serialized size stays bounded after heavy churn.
    assert!(ledger.encode().unwrap().len() <= MAX_LEDGER_BYTES);
}

#[test]
fn worst_case_ids_stay_within_serialized_bound_or_refuse_atomically() {
    let mut ledger = Ledger::new();
    for episode in 1..=MAX_EPISODES as u64 + 8 {
        let batch: Vec<_> = (0..8)
            .map(|n| cand(&format!("{:0>128}", ((episode - 1) * 8 + n) % 2048), 1))
            .collect();
        let before = ledger.encode().unwrap();
        match ledger.serve(episode, &batch) {
            Ok(_) => {
                for c in &batch {
                    let before = ledger.encode().unwrap();
                    match ledger.record_outcome(episode, &c.id, 1, 1000) {
                        Ok(_) => {}
                        Err(InfluenceError::Limit(_)) => {
                            assert_eq!(ledger.encode().unwrap(), before);
                        }
                        Err(other) => panic!("{other:?}"),
                    }
                }
            }
            Err(InfluenceError::Limit(_)) => {
                assert_eq!(ledger.encode().unwrap(), before);
            }
            Err(other) => panic!("{other:?}"),
        }
        assert!(ledger.encode().unwrap().len() <= MAX_LEDGER_BYTES);
    }
    let bytes = ledger.encode().unwrap();
    assert_eq!(Ledger::decode(&bytes).unwrap(), ledger);
}

#[test]
fn exact_id_and_outcome_bounds_extreme_integer_arithmetic() {
    let mut l = Ledger::new();
    let id = "é".repeat(MAX_ID_BYTES / 2);
    l.serve(1, &[cand(&id, u64::MAX)]).unwrap();
    let bytes = l.encode().unwrap();
    assert!(l.serve(2, &[cand(&(id.clone() + "x"), 1)]).is_err());
    assert!(
        l.record_outcome(1, &"x".repeat(MAX_ID_BYTES + 1), 1, 0)
            .is_err()
    );
    assert_eq!(l.encode().unwrap(), bytes);
    assert_eq!(boosted_score(u64::MAX, i64::MAX), u64::MAX);
    assert_eq!(boosted_score(u64::MAX, i64::MIN), u64::MAX / 2);
    assert_eq!(boosted_score(1000, PPM), 1500);
    assert_eq!(boosted_score(1000, -PPM), 500);
    // Canonical fixture at the folded outcome ceiling, with the active window full.
    let mut l = Ledger::new();
    for e in 1..=MAX_EPISODES as u64 + 1 {
        l.serve(e, &[cand("a", 1)]).unwrap();
    }
    let text = String::from_utf8(l.encode().unwrap())
        .unwrap()
        .replace(
            "\"count\":0",
            &format!("\"count\":{}", MAX_OUTCOMES_PER_RECORD - 1),
        )
        .replace(
            "\"sum_permille\":0",
            &format!(
                "\"sum_permille\":{}",
                1000i64 * (MAX_OUTCOMES_PER_RECORD as i64 - 1)
            ),
        )
        .replace("\"evicted_through\":1", "\"evicted_through\":1000000");
    // Move retained episode numbers above the watermark while preserving canonical order.
    let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let old = v["episodes"].as_object().unwrap().clone();
    v["episodes"] = serde_json::Value::Object(
        old.into_iter()
            .map(|(k, x)| ((k.parse::<u64>().unwrap() + 1000000).to_string(), x))
            .collect(),
    );
    v["last_episode"] = (1000000 + MAX_EPISODES as u64 + 1).into();
    // Value sorts outer fields differently; construct the canonical field order explicitly.
    let fixture = format!(
        "{{\"version\":1,\"last_episode\":{},\"evicted_through\":1000000,\"records\":{{\"a\":{{\"revision\":1,\"count\":{},\"sum_permille\":{}}}}},\"episodes\":{}}}",
        v["last_episode"],
        MAX_OUTCOMES_PER_RECORD - 1,
        1000i64 * (MAX_OUTCOMES_PER_RECORD as i64 - 1),
        serde_json::to_string(&v["episodes"]).unwrap().replace(
            "\"outcomes\":{},\"served\":{\"a\":1}",
            "\"served\":{\"a\":1},\"outcomes\":{}"
        )
    );
    let mut full = Ledger::decode(fixture.as_bytes()).unwrap();
    full.record_outcome(1000002, "a", 1, 1000).unwrap();
    assert_eq!(full.weight_ppm("a", 1), 999996);
    let before = full.encode().unwrap();
    assert_eq!(
        full.record_outcome(1000003, "a", 1, 1000),
        Err(InfluenceError::Limit("outcomes"))
    );
    assert_eq!(full.encode().unwrap(), before);
}
