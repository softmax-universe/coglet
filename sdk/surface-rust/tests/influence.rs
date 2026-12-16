use coglet_surface_rust::influence::*;
fn cand(id: &str, revision: u64) -> Candidate {
    Candidate {
        id: id.into(),
        revision,
    }
}
#[test]
fn fixed_vectors_prior_four_and_signed_truncation() {
    let mut l = Ledger::new();
    for (episode, score, expected) in [
        (1, 1000, 200000),
        (2, -999, 166),
        (3, -1000, -142714),
        (4, 333, -83250),
    ] {
        l.serve(episode, &[cand("a", 1)]).unwrap();
        l.record_outcome(episode, "a", 1, score).unwrap();
        assert_eq!(l.weight_ppm("a", 1), expected);
    }
}
#[test]
fn duplicate_feedback_is_idempotent_and_conflicting_scores_refuse() {
    let mut ledger = Ledger::new();
    ledger.serve(1, &[cand("a", 1), cand("b", 1)]).unwrap();
    assert_eq!(ledger.record_outcome(1, "a", 1, 800), Ok(Feedback::Applied));
    let once = ledger.encode().unwrap();
    for _ in 0..5 {
        assert_eq!(
            ledger.record_outcome(1, "a", 1, 800),
            Ok(Feedback::Duplicate)
        );
    }
    assert_eq!(ledger.encode().unwrap(), once);
    assert_eq!(
        ledger.record_outcome(1, "a", 1, -800),
        Err(InfluenceError::Conflict)
    );
    assert_eq!(ledger.encode().unwrap(), once);
    assert_eq!(ledger.weight_ppm("a", 1), 800 * 1000 / 5);
}

#[test]
fn stale_unserved_and_unknown_feedback_refuse_without_change() {
    let mut ledger = Ledger::new();
    ledger.serve(1, &[cand("b-helpful", 1)]).unwrap();
    // Record is revised and the new revision served in episode 2.
    ledger.serve(2, &[cand("b-helpful", 2)]).unwrap();
    let snapshot = ledger.encode().unwrap();
    // Old revision in the old episode is stale; new revision never served in episode 1.
    assert_eq!(
        ledger.record_outcome(1, "b-helpful", 1, 1000),
        Err(InfluenceError::Stale)
    );
    assert_eq!(
        ledger.record_outcome(1, "b-helpful", 2, 1000),
        Err(InfluenceError::RevisionMismatch)
    );
    assert_eq!(
        ledger.record_outcome(2, "b-helpful", 1, 1000),
        Err(InfluenceError::RevisionMismatch)
    );
    assert_eq!(
        ledger.record_outcome(2, "missing", 1, 1000),
        Err(InfluenceError::NotServed)
    );
    assert_eq!(
        ledger.record_outcome(3, "b-helpful", 2, 1000),
        Err(InfluenceError::UnknownEpisode)
    );
    assert_eq!(
        ledger.record_outcome(0, "b-helpful", 2, 1000),
        Err(InfluenceError::UnknownEpisode)
    );
    assert_eq!(ledger.encode().unwrap(), snapshot);
    // The new revision starts at zero and then accepts exact feedback.
    assert_eq!(ledger.weight_ppm("b-helpful", 2), 0);
    assert_eq!(
        ledger.record_outcome(2, "b-helpful", 2, 1000),
        Ok(Feedback::Applied)
    );
    assert_eq!(ledger.weight_ppm("b-helpful", 1), 0);
    // Serving an older revision than already tracked refuses.
    assert_eq!(
        ledger.serve(3, &[cand("b-helpful", 1)]),
        Err(InfluenceError::Stale)
    );
}

#[test]
fn score_boundaries_and_invalid_inputs_refuse_atomically() {
    let mut ledger = Ledger::new();
    ledger.serve(1, &[cand("a", 1)]).unwrap();
    ledger.serve(2, &[cand("a", 1)]).unwrap();
    let before = ledger.encode().unwrap();
    for bad in [1001, -1001, i32::MAX, i32::MIN, 2000] {
        assert_eq!(
            ledger.record_outcome(1, "a", 1, bad),
            Err(InfluenceError::ScoreRange)
        );
    }
    assert_eq!(ledger.encode().unwrap(), before);
    assert_eq!(
        ledger.record_outcome(1, "a", 1, 1000),
        Ok(Feedback::Applied)
    );
    assert_eq!(
        ledger.record_outcome(2, "a", 1, -1000),
        Ok(Feedback::Applied)
    );
    assert_eq!(ledger.weight_ppm("a", 1), 0);
    // Episode order: zero, repeated and decreasing numbers refuse.
    for episode in [0, 1, 2] {
        assert_eq!(
            ledger.serve(episode, &[cand("a", 1)]),
            Err(InfluenceError::EpisodeOrder)
        );
    }
    // Candidate validation.
    let long = "x".repeat(129);
    let nine: Vec<_> = (0..9).map(|n| cand(&format!("r{n}"), 1)).collect();
    let after = ledger.encode().unwrap();
    for bad in [
        vec![],
        vec![cand("", 1)],
        vec![cand(&long, 1)],
        vec![cand("bad\nid", 1)],
        vec![cand("a", 0)],
        vec![cand("a", 1), cand("a", 1)],
        nine,
    ] {
        assert!(ledger.serve(3, &bad).is_err());
    }
    assert_eq!(ledger.encode().unwrap(), after);
    assert_eq!(ledger.last_episode(), 2);
    // Exactly eight candidates are accepted.
    let eight: Vec<_> = (0..8).map(|n| cand(&format!("r{n}"), 1)).collect();
    assert_eq!(ledger.serve(3, &eight).unwrap().len(), 8);
}

#[test]
fn snapshot_rejects_sum_opposite_to_retained_outcomes() {
    for score in [-1000, 1000] {
        let mut ledger = Ledger::new();
        ledger.serve(1, &[cand("a", 1)]).unwrap();
        ledger.record_outcome(1, "a", 1, score).unwrap();
        let bytes = ledger.encode().unwrap();
        let damaged = String::from_utf8(bytes.clone()).unwrap().replacen(
            &format!("\"sum_permille\":{score}"),
            &format!("\"sum_permille\":{}", -score),
            1,
        );
        assert_eq!(
            Ledger::decode(damaged.as_bytes()),
            Err(InfluenceError::Invalid("snapshot"))
        );
        assert_eq!(Ledger::decode(&bytes).unwrap().encode().unwrap(), bytes);
    }
}

#[test]
fn snapshot_rejects_unexplained_outcomes_before_first_eviction() {
    let mut ledger = Ledger::new();
    // Gaps in caller episode numbers are not evictions.
    ledger
        .serve(100, &[cand("a", 1), cand("unscored", 1)])
        .unwrap();
    ledger.record_outcome(100, "a", 1, 500).unwrap();
    let bytes = String::from_utf8(ledger.encode().unwrap()).unwrap();
    for damaged in [
        bytes.replacen("\"count\":1", "\"count\":2", 1),
        bytes.replacen("\"count\":0", "\"count\":1", 1),
    ] {
        assert_eq!(
            Ledger::decode(damaged.as_bytes()),
            Err(InfluenceError::Invalid("snapshot"))
        );
    }
}

#[test]
fn snapshot_accepts_valid_evicted_outcome_residual() {
    for score in [-1000, 1000] {
        let mut ledger = Ledger::new();
        for episode in 1..=MAX_EPISODES as u64 + 1 {
            ledger.serve(episode, &[cand("a", 1)]).unwrap();
            if episode <= 2 {
                ledger.record_outcome(episode, "a", 1, score).unwrap();
            }
        }
        assert_eq!(ledger.evicted_through(), 1);
        let bytes = ledger.encode().unwrap();
        let restored = Ledger::decode(&bytes).unwrap();
        assert_eq!(restored, ledger);
        assert_eq!(restored.encode().unwrap(), bytes);
        // Globally bounded sums still refuse if one evicted outcome cannot explain
        // the residual after subtracting the retained score.
        let text = String::from_utf8(bytes).unwrap();
        let damaged = text.replacen(
            &format!("\"sum_permille\":{}", score * 2),
            &format!("\"sum_permille\":{}", -score * 2),
            1,
        );
        assert_eq!(
            Ledger::decode(damaged.as_bytes()),
            Err(InfluenceError::Invalid("snapshot"))
        );
        let damaged = text.replacen("\"count\":2", "\"count\":3", 1);
        assert_eq!(
            Ledger::decode(damaged.as_bytes()),
            Err(InfluenceError::Invalid("snapshot"))
        );
    }
}

#[test]
fn snapshot_accepts_revision_reset_with_retained_old_outcomes() {
    let mut ledger = Ledger::new();
    ledger.serve(1, &[cand("a", 1)]).unwrap();
    ledger.record_outcome(1, "a", 1, 1000).unwrap();
    ledger.serve(2, &[cand("a", 2)]).unwrap();
    for score in [None, Some(-500)] {
        if let Some(score) = score {
            ledger.record_outcome(2, "a", 2, score).unwrap();
        }
        let bytes = ledger.encode().unwrap();
        assert_eq!(Ledger::decode(&bytes).unwrap(), ledger);
        assert_eq!(Ledger::decode(&bytes).unwrap().encode().unwrap(), bytes);
    }
}

#[test]
fn snapshot_extreme_signed_sums_refuse_without_panicking() {
    let mut ledger = Ledger::new();
    ledger.serve(1, &[cand("a", 1)]).unwrap();
    let bytes = ledger.encode().unwrap();
    for sum in [i64::MIN, i64::MAX, -1001, 1001] {
        let mut value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        value["records"]["a"]["sum_permille"] = sum.into();
        let invalid = serde_json::to_vec(&value).unwrap();
        assert!(Ledger::decode(&invalid).is_err());
        assert_eq!(ledger.encode().unwrap(), bytes);
    }
}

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
fn weights_are_damped_monotone_and_never_reach_the_extremes() {
    let mut ledger = Ledger::new();
    let mut last = 0;
    for episode in 1..=200u64 {
        ledger.serve(episode, &[cand("a", 1)]).unwrap();
        ledger.record_outcome(episode, "a", 1, 1000).unwrap();
        let weight = ledger.weight_ppm("a", 1);
        assert!(weight >= last && weight < PPM);
        last = weight;
    }
    assert!(last > 900_000);
    assert!(boosted_score(1000, last) > 1000);
    assert_eq!(boosted_score(0, last), 0);
}
#[test]
fn fifty_episodes_preserve_text_provenance_and_authorized_set() {
    let records = [
        ("a-bad", "guess flags", "source-a"),
        ("b-good", "read runbook", "source-b"),
    ];
    let before = records;
    let candidates = [cand(records[0].0, 1), cand(records[1].0, 1)];
    let mut l = Ledger::new();
    assert_eq!(l.rank(&candidates).unwrap()[0].id, "a-bad");
    for e in 1..=50 {
        l.serve(e, &candidates).unwrap();
        l.record_outcome(e, "a-bad", 1, -900).unwrap();
        l.record_outcome(e, "b-good", 1, 900).unwrap();
    }
    let ranked = l.rank(&candidates).unwrap();
    assert_eq!(
        ranked.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        ["b-good", "a-bad"]
    );
    let observations: Vec<_> = ranked
        .iter()
        .map(|r| records.iter().find(|x| x.0 == r.id).unwrap())
        .collect();
    assert_eq!(observations[0].1, "read runbook");
    assert_eq!(records, before);
    // A reader authorized for just a-bad cannot receive b-good via influence.
    assert_eq!(l.serve(51, &candidates[..1]).unwrap().len(), 1);
    assert_eq!(
        l.record_outcome(51, "b-good", 1, 900),
        Err(InfluenceError::NotServed)
    );
    assert!(
        !String::from_utf8(l.encode().unwrap())
            .unwrap()
            .contains("runbook")
    );
}

#[test]
fn canonical_snapshot_replay_and_malformed_restore() {
    let mut l = Ledger::new();
    l.serve(1, &[cand("a", 1)]).unwrap();
    l.record_outcome(1, "a", 1, -999).unwrap();
    // Shared fixed snapshot vector: compact ordered fields and truncation toward zero.
    let expected = br#"{"version":1,"last_episode":1,"evicted_through":0,"records":{"a":{"revision":1,"count":1,"sum_permille":-999}},"episodes":{"1":{"served":{"a":1},"outcomes":{"a":-999}}}}"#;
    assert_eq!(l.encode().unwrap(), expected);
    assert_eq!(l.weight_ppm("a", 1), -199800);
    let mut restored = Ledger::decode(expected).unwrap();
    assert_eq!(restored.digest(), l.digest());
    assert_eq!(
        restored.record_outcome(1, "a", 1, -999),
        Ok(Feedback::Duplicate)
    );
    assert_eq!(
        restored.record_outcome(1, "a", 1, 999),
        Err(InfluenceError::Conflict)
    );
    for state in [&mut l, &mut restored] {
        state.serve(2, &[cand("a", 2)]).unwrap();
        state.record_outcome(2, "a", 2, 123).unwrap();
    }
    assert_eq!(l.encode(), restored.encode());
    let text = String::from_utf8(expected.to_vec()).unwrap();
    for bad in [
        text.replacen(',', ", ", 1),
        text.clone() + "\n",
        text.replace("\"version\":1", "\"version\":2"),
        text.replace("\"version\":1", "\"version\":1,\"extra\":0"),
        text.replace("\"last_episode\":1", "\"last_episode\":2"),
        text.replace("\"evicted_through\":0", "\"evicted_through\":1"),
        text.replace("\"revision\":1", "\"revision\":2"),
        text.replace("\"a\":-999", "\"missing\":-999"),
        text.replace("\"a\":-999", "\"a\":1001"),
        text.replace("\"version\":1", "\"version\":1,\"version\":1"),
        "{}".into(),
        String::new(),
        "[[]]".into(),
    ] {
        assert!(Ledger::decode(bad.as_bytes()).is_err(), "accepted {bad}");
    }
    assert_eq!(
        Ledger::decode(&vec![b' '; MAX_LEDGER_BYTES]),
        Err(InfluenceError::Invalid("snapshot"))
    );
    assert_eq!(
        Ledger::decode(&vec![b' '; MAX_LEDGER_BYTES + 1]),
        Err(InfluenceError::Limit("bytes"))
    );
    assert!(Ledger::decode(&[0xff]).is_err());
    assert_eq!(
        Ledger::decode(&Ledger::new().encode().unwrap()).unwrap(),
        Ledger::new()
    );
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
#[test]
fn restore_refuses_folded_outcomes_for_revision_reset_in_retained_window() {
    let mut l = Ledger::new();
    for e in 1..=MAX_EPISODES as u64 + 1 {
        l.serve(e, &[cand("a", if e < 100 { 1 } else { 2 })])
            .unwrap();
    }
    let bytes = l.encode().unwrap();
    assert_eq!(Ledger::decode(&bytes).unwrap(), l);
    let forged = String::from_utf8(bytes)
        .unwrap()
        .replace("\"count\":0", "\"count\":1")
        .replace("\"sum_permille\":0", "\"sum_permille\":1000");
    assert_eq!(
        Ledger::decode(forged.as_bytes()),
        Err(InfluenceError::Invalid("snapshot"))
    );
}
