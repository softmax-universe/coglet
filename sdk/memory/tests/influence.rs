use coglet_memory::index::*;
use coglet_memory::influence::*;
use coglet_memory::recall;

fn record(id: &str, text: &str, revision: u64) -> IndexedRecord {
    IndexedRecord {
        id: id.into(),
        text: text.into(),
        revision,
        provenance: Provenance {
            origin: Origin::Local,
            source_id: "synthetic-source".into(),
            source_generation: 1,
            owner_principal: "synthetic-owner".into(),
            scope: "test".into(),
        },
    }
}
fn cand(id: &str, revision: u64) -> Candidate {
    Candidate {
        id: id.into(),
        revision,
    }
}
fn ids(ranked: &[Ranked]) -> Vec<&str> {
    ranked.iter().map(|r| r.id.as_str()).collect()
}
/// "a-unhelpful" sorts before "b-helpful", so the unweighted order is the wrong one.
fn corpus() -> Index {
    Index::build(
        INDEX_VERSION,
        vec![
            record(
                "b-helpful",
                "deploy the service with the checked runbook",
                1,
            ),
            record("a-unhelpful", "deploy the service by guessing flags", 1),
            record("c-other", "deploy service notes", 1),
        ],
    )
    .unwrap()
}

fn helpful_score(episode: u64) -> i32 {
    500 + (episode as i32 * 7) % 501
}

/// 50 episodes: helpful records score high, unhelpful ones low; deterministic.
fn run_fifty(index: &Index) -> Ledger {
    let mut ledger = Ledger::new();
    for episode in 1..=50u64 {
        let ranked = ledger.recall(index, episode, "deploy service", 8).unwrap();
        assert_eq!(ranked.len(), 3);
        let helpful = helpful_score(episode);
        let unhelpful = -(300 + (episode as i32 * 11) % 701);
        assert_eq!(
            ledger.record_outcome(episode, "b-helpful", 1, helpful),
            Ok(Feedback::Applied)
        );
        assert_eq!(
            ledger.record_outcome(episode, "a-unhelpful", 1, unhelpful),
            Ok(Feedback::Applied)
        );
    }
    ledger
}

#[test]
fn fifty_episodes_rank_helpful_above_unhelpful_without_touching_records() {
    let index = corpus();
    let before = index.encode().unwrap();
    let mut ledger = Ledger::new();
    // Before any feedback the stable tie order is ascending ID.
    let first = ledger.recall(&index, 1, "deploy service", 8).unwrap();
    assert_eq!(ids(&first), ["a-unhelpful", "b-helpful", "c-other"]);
    let ledger = run_fifty(&index);
    let mut ledger = ledger;
    let ranked = ledger.recall(&index, 51, "deploy service", 8).unwrap();
    assert_eq!(ids(&ranked), ["b-helpful", "c-other", "a-unhelpful"]);
    assert!(ranked[0].weight_ppm > 0 && ranked[2].weight_ppm < 0);
    assert_eq!(ranked[1].weight_ppm, 0);
    assert!(ranked[0].weight_ppm < PPM && ranked[2].weight_ppm > -PPM);
    // Source records are byte-identical: influence only re-orders.
    assert_eq!(index.encode().unwrap(), before);
    // The ledger bytes never contain record text.
    let text = String::from_utf8(ledger.encode().unwrap()).unwrap();
    assert!(!text.contains("runbook") && !text.contains("guessing"));
}

#[test]
fn identical_replay_gives_identical_bytes_and_digest() {
    let index = corpus();
    let (a, b) = (run_fifty(&index), run_fifty(&index));
    assert_eq!(a, b);
    assert_eq!(a.encode().unwrap(), b.encode().unwrap());
    assert_eq!(a.digest().unwrap(), b.digest().unwrap());
    // A different outcome changes the digest.
    let mut c = run_fifty(&index);
    c.serve(51, &[cand("c-other", 1)]).unwrap();
    assert_ne!(a.digest().unwrap(), c.digest().unwrap());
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
    let mut index = corpus();
    let mut ledger = Ledger::new();
    ledger.recall(&index, 1, "deploy service", 8).unwrap();
    // Record is revised and the new revision served in episode 2.
    index
        .write_local(
            record("b-helpful", "deploy the service with the new runbook", 2),
            Some(1),
        )
        .unwrap();
    ledger.recall(&index, 2, "deploy service", 8).unwrap();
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
fn snapshot_reload_roundtrips_and_refuses_damage() {
    let index = corpus();
    let ledger = run_fifty(&index);
    let bytes = ledger.encode().unwrap();
    let mut reloaded = Ledger::decode(&bytes).unwrap();
    assert_eq!(reloaded, ledger);
    assert_eq!(reloaded.digest().unwrap(), ledger.digest().unwrap());
    // Reloaded state keeps refusing replays and keeps ranking identically.
    assert_eq!(
        reloaded.record_outcome(50, "b-helpful", 1, helpful_score(50)),
        Ok(Feedback::Duplicate)
    );
    assert_eq!(
        reloaded.rank(&[cand("a-unhelpful", 1), cand("b-helpful", 1)]),
        ledger.rank(&[cand("a-unhelpful", 1), cand("b-helpful", 1)])
    );
    let text = String::from_utf8(bytes.clone()).unwrap();
    let spaced = text.replacen(',', ", ", 1);
    let mut damaged: Vec<Vec<u8>> = vec![
        spaced.into_bytes(),
        text.replace("\"version\":1", "\"version\":2").into_bytes(),
        text.replace("\"version\":1", "\"version\":1,\"extra\":0")
            .into_bytes(),
        text.replace("\"sum_permille\":", "\"sum_permille\":9")
            .into_bytes(),
        bytes[..bytes.len() - 1].to_vec(),
        b"{}".to_vec(),
        vec![],
        vec![0xff; 8],
        vec![b' '; MAX_LEDGER_BYTES + 1],
    ];
    let mut with_newline = bytes.clone();
    with_newline.push(b'\n');
    damaged.push(with_newline);
    for bad in damaged {
        assert!(Ledger::decode(&bad).is_err());
    }
    // Retained outcomes that no tally explains refuse.
    let mut lopsided = Ledger::new();
    lopsided.serve(1, &[cand("a", 1)]).unwrap();
    lopsided.record_outcome(1, "a", 1, 10).unwrap();
    let forged = String::from_utf8(lopsided.encode().unwrap())
        .unwrap()
        .replace("\"count\":1", "\"count\":0")
        .replace("\"sum_permille\":10", "\"sum_permille\":0");
    assert!(Ledger::decode(forged.as_bytes()).is_err());
    // Empty ledger round-trips.
    let empty = Ledger::new();
    assert_eq!(Ledger::decode(&empty.encode().unwrap()).unwrap(), empty);
}

#[test]
fn authorization_filter_stays_with_the_caller() {
    let index = corpus();
    let mut ledger = run_fifty(&index);
    // The caller hides "b-helpful" from this reader; influence cannot resurrect it.
    let visible: Vec<_> = index
        .query("deploy service", 8)
        .unwrap()
        .into_iter()
        .filter(|c| c.id != "b-helpful")
        .collect();
    let ranked = ledger.serve(51, &visible).unwrap();
    assert_eq!(ids(&ranked), ["c-other", "a-unhelpful"]);
    assert_eq!(
        ledger.record_outcome(51, "b-helpful", 1, 1000),
        Err(InfluenceError::NotServed)
    );
    // No match: no episode consumed.
    let none = ledger.recall(&index, 52, "nonexistent", 8).unwrap();
    assert!(none.is_empty());
    assert_eq!(ledger.last_episode(), 51);
    // Index refusals pass through unchanged.
    assert!(matches!(
        ledger.recall(&index, 52, "é --", 8),
        Err(InfluenceError::Index(_))
    ));
}

#[test]
fn composes_with_real_recall_hits_without_changing_text() {
    let mut store = recall::Store::new(recall::Config::default()).unwrap();
    for (id, text) in [
        ("m-good", "the gate code is open"),
        ("m-bad", "the gate code is wrong"),
    ] {
        store
            .remember(&recall::NewMemory {
                id: id.into(),
                text: text.into(),
                tags: vec![],
                kind: recall::Kind::Fact,
                weight_permille: 1000,
                writer: "ann".into(),
                witnesses: vec!["ann".into()],
                pinned: false,
                now_ms: 0,
            })
            .unwrap();
    }
    let query = recall::Query {
        reader: "ann".into(),
        text: "gate code".into(),
        tags: vec![],
        embedding: None,
        seed: 7,
        limit: 4,
    };
    let hits = store.recall(&query, 1000).unwrap();
    assert_eq!(hits.len(), 2);
    let mut ledger = Ledger::new();
    for episode in 1..=50u64 {
        ledger
            .serve(episode, &[cand("m-good", 1), cand("m-bad", 1)])
            .unwrap();
        ledger.record_outcome(episode, "m-good", 1, 900).unwrap();
        ledger.record_outcome(episode, "m-bad", 1, -900).unwrap();
    }
    let reranked = ledger.rerank_hits(&hits, |_| Some(1));
    assert_eq!(reranked.len(), hits.len());
    assert_eq!(reranked[0].id, "m-good");
    assert!(reranked[0].score > reranked[1].score);
    for hit in &reranked {
        let original = hits.iter().find(|h| h.id == hit.id).unwrap();
        assert_eq!(hit.text, original.text);
        assert_eq!(hit.chance_ppm, original.chance_ppm);
    }
    // Unknown revision means weight zero: scores unchanged.
    let plain = ledger.rerank_hits(&hits, |_| None);
    assert!(plain.iter().all(|h| hits.iter().any(|o| o == h)));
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
