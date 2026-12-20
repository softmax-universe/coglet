use super::cand;
use coglet_surface_rust::influence::*;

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
