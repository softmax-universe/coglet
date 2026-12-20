#![allow(non_snake_case)]
use coglet_guest_rust::recall_reinforcement::*;

// Shipped local SDK oracle, compiled offline without a new dependency.
#[allow(dead_code)]
#[path = "../../memory/src/recall.rs"]
mod memory;
#[allow(dead_code)]
#[path = "../../surface-rust/src/recall_selection.rs"]
mod selection;

fn episode(id: &str) -> Record {
    initialize(id, Kind::Episode, 1000, false, 0).unwrap()
}
fn snapshot(records: Vec<Record>) -> Snapshot {
    Snapshot {
        clock_ms: 0,
        records,
    }
}
fn ids(names: &[&str]) -> Vec<String> {
    names.iter().map(|s| (*s).into()).collect()
}

#[test]
fn EpisodeFactInitialization() {
    for (kind, days) in [(Kind::Episode, 1), (Kind::Fact, 4)] {
        for weight in [1, 333, 1000, 100_000] {
            let r = initialize("é", kind, weight, true, u64::MAX).unwrap();
            assert_eq!(r.stability_ms, days * DAY_MS * u64::from(weight) / 1000);
            assert_eq!(
                (r.created_ms, r.last_used_ms, r.uses),
                (u64::MAX, u64::MAX, 0)
            );
            assert!(r.pinned);
        }
    }
    for weight in [0, 100_001, u32::MAX] {
        assert_eq!(
            initialize("x", Kind::Fact, weight, false, 0),
            Err(Error::InvalidWeight)
        );
    }
    for id in ["".to_string(), "x\n".into(), "é".repeat(65)] {
        assert_eq!(
            initialize(&id, Kind::Fact, 1000, false, 0),
            Err(Error::InvalidId)
        );
    }
    assert!(initialize(&"é".repeat(64), Kind::Fact, 1000, false, 0).is_ok());
}

#[test]
fn RustGrowthVectors() {
    assert_eq!(chance_ppm(10 * DAY_MS, DAY_MS), 546_711);
    for kind in [Kind::Episode, Kind::Fact] {
        for weight in [1, 333, 1000, 100_000] {
            for forgetfulness in [0, 500, 1000, 1_000_000] {
                let mut oracle = memory::Store::new(memory::Config {
                    forgetfulness_permille: forgetfulness,
                    ..Default::default()
                })
                .unwrap();
                oracle
                    .remember(&memory::NewMemory {
                        id: "m".into(),
                        text: "note".into(),
                        tags: vec![],
                        kind: match kind {
                            Kind::Episode => memory::Kind::Episode,
                            Kind::Fact => memory::Kind::Fact,
                        },
                        weight_permille: weight,
                        writer: "caller".into(),
                        witnesses: vec![],
                        pinned: false,
                        now_ms: 0,
                    })
                    .unwrap();
                let mut state = snapshot(vec![initialize("m", kind, weight, false, 0).unwrap()]);
                for now in [0, 1, DAY_MS, 7 * DAY_MS, 10 * DAY_MS, u64::MAX] {
                    oracle.touch("m", now).unwrap();
                    state = batch_touch(&state, &ids(&["m"]), now, forgetfulness).unwrap();
                    let expected = oracle.get("m").unwrap();
                    assert_eq!(state.records[0].stability_ms, expected.stability_ms);
                    assert_eq!(state.records[0].last_used_ms, expected.last_used_ms);
                    assert_eq!(state.records[0].uses, expected.uses);
                }
            }
        }
    }
    let original = snapshot(vec![episode("m")]);
    let grown = batch_touch(&original, &ids(&["m"]), 10 * DAY_MS, 1000).unwrap();
    assert_eq!(grown.records[0].stability_ms, 673_862_544);
    assert_eq!(original.records[0], episode("m"));
}

#[test]
fn WeeklyReuse() {
    let mut state = snapshot(vec![episode("m")]);
    for week in 1..=12u64 {
        let now = week * 7 * DAY_MS;
        if week > 2 {
            assert!(
                chance_ppm(
                    now - state.records[0].last_used_ms,
                    state.records[0].stability_ms
                ) > 750_000
            );
        }
        state = batch_touch(&state, &ids(&["m"]), now, 1000).unwrap();
    }
    assert!(chance_ppm(14 * DAY_MS, state.records[0].stability_ms) > 750_000);
    assert!(chance_ppm(98 * DAY_MS, DAY_MS) < 250_000);
    assert_eq!(state.records[0].uses, 12);
}

#[test]
fn PinnedAndSaturation() {
    let mut pin = episode("pin");
    pin.pinned = true;
    pin.uses = u32::MAX;
    let mut cap = episode("cap");
    cap.stability_ms = MAX_STABILITY_MS;
    cap.uses = u32::MAX - 1;
    let original = snapshot(vec![pin, cap, episode("untouched")]);
    let next = batch_touch(&original, &ids(&["pin", "cap"]), u64::MAX, 1_000_000).unwrap();
    assert_eq!(next.records[0].stability_ms, DAY_MS);
    assert_eq!(next.records[1].stability_ms, MAX_STABILITY_MS);
    assert_eq!(
        (next.records[0].uses, next.records[1].uses),
        (u32::MAX, u32::MAX)
    );
    assert_eq!(next.records[0].last_used_ms, u64::MAX);
    assert_eq!(next.records[2], original.records[2]);
    let again = batch_touch(&next, &ids(&["cap"]), u64::MAX, 1000).unwrap();
    assert_eq!(again.records[1].uses, u32::MAX);
    let never_fade = batch_touch(&original, &ids(&["cap"]), u64::MAX, 0).unwrap();
    assert_eq!(never_fade.records[1].stability_ms, MAX_STABILITY_MS);
}

fn refused(state: &Snapshot, touches: &[String], now: u64, forgetting: u32, expected: Error) {
    let before = serde_json::to_vec(&(state, touches)).unwrap();
    assert_eq!(batch_touch(state, touches, now, forgetting), Err(expected));
    assert_eq!(serde_json::to_vec(&(state, touches)).unwrap(), before);
}

#[test]
fn BatchRefusalIsAtomic() {
    let state = snapshot(vec![episode("a"), episode("unused")]);
    refused(&state, &ids(&["a", "missing"]), 1, 1000, Error::UnknownId);
    refused(&state, &ids(&["a", "a"]), 1, 1000, Error::DuplicateId);
    refused(&state, &ids(&["a", "\n"]), 1, 1000, Error::InvalidId);
    refused(&state, &[], 1, 1_000_001, Error::Limit("forgetfulness"));
    refused(
        &state,
        &vec!["a".into(); MAX_TOUCH_IDS + 1],
        1,
        1000,
        Error::Limit("touch IDs"),
    );
    for field in 0..8 {
        let mut bad = state.clone();
        let r = &mut bad.records[1]; // All malformed unused records must refuse.
        let expected = match field {
            0 => {
                r.stability_ms = 0;
                Error::InvalidState
            }
            1 => {
                r.stability_ms = MAX_STABILITY_MS + 1;
                Error::InvalidState
            }
            2 => {
                r.created_ms = 1;
                Error::InvalidState
            }
            3 => {
                r.last_used_ms = 1;
                Error::InvalidState
            }
            4 => {
                r.weight_permille = 0;
                Error::InvalidWeight
            }
            5 => {
                r.id = "a".into();
                Error::DuplicateId
            }
            6 => {
                r.id.clear();
                Error::InvalidId
            }
            _ => {
                r.weight_permille = 100_001;
                r.pinned = true;
                Error::InvalidWeight
            }
        };
        refused(&bad, &ids(&["a"]), 10, 1000, expected);
        refused(&bad, &[], 10, 1000, expected);
    }
    let advanced = batch_touch(&state, &[], 100, 1000).unwrap();
    assert_eq!(advanced.records, state.records);
    refused(&advanced, &[], 99, 1000, Error::ClockRegressed);
    assert_eq!(batch_touch(&advanced, &[], 100, 1000).unwrap(), advanced);
    let empty = batch_touch(&snapshot(vec![]), &[], 100, 1000).unwrap();
    refused(&empty, &[], 99, 1000, Error::ClockRegressed);
    let many: Vec<_> = (0..MAX_RECORDS)
        .map(|i| episode(&format!("m{i}")))
        .collect();
    let touches: Vec<_> = many.iter().map(|r| r.id.clone()).collect();
    let exact = snapshot(many);
    let next = batch_touch(&exact, &touches, 1, 1000).unwrap();
    assert_eq!(next.records.len(), MAX_RECORDS);
    assert!(next.records.iter().all(|r| r.uses == 1));
    let mut over = exact;
    over.records.push(episode("over"));
    refused(&over, &[], 1, 1000, Error::Limit("records"));
}

#[test]
fn OfflineSelectionReplay() {
    // Select via the existing local SDK, independent of pending guest selection.
    // Text and query are serialized too; there is no provider or Host instance.
    let state = snapshot(vec![
        episode("a"),
        initialize("b", Kind::Fact, 1000, true, 0).unwrap(),
    ]);
    let input = serde_json::to_vec(&(
        state.clone(),
        vec!["red door", "blue door"],
        "door",
        7u64,
        DAY_MS,
    ))
    .unwrap();
    let run = || {
        let (state, texts, query, seed, now): (Snapshot, Vec<String>, String, u64, u64) =
            serde_json::from_slice(&input).unwrap();
        let before = state.clone();
        let records: Vec<_> = state
            .records
            .iter()
            .zip(texts)
            .map(|(r, text)| selection::RecallRecord {
                id: r.id.clone(),
                text,
                tags: vec![],
                weight_permille: r.weight_permille,
                pinned: r.pinned,
                last_used_ms: r.last_used_ms,
                stability_ms: r.stability_ms,
            })
            .collect();
        let hits = selection::select_recall(
            &records,
            &selection::RecallQuery {
                text: query,
                tags: vec![],
                seed,
                limit: 2,
                forgetfulness_permille: 1000,
            },
            now,
        )
        .unwrap();
        assert_eq!(state, before, "selection alone is never use");
        assert!(!hits.is_empty());
        let touches: Vec<_> = hits.iter().map(|h| h.id.clone()).collect();
        let next = batch_touch(&state, &touches, now, 1000).unwrap();
        assert_eq!(state, before);
        for r in &next.records {
            assert_eq!(r.uses, u32::from(touches.contains(&r.id)));
        }
        let output_hits: Vec<_> = hits
            .iter()
            .map(|h| (&h.id, &h.text, h.score, h.chance_ppm))
            .collect();
        serde_json::to_vec(&(output_hits, next)).unwrap()
    };
    assert_eq!(run(), run());
    assert_eq!(state.records[0].uses, 0);
}
