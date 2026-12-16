use super::cand;
use coglet_surface_rust::influence::*;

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
