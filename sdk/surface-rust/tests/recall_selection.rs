use coglet_surface_rust::recall_selection::*;

fn record(id: &str) -> RecallRecord {
    RecallRecord {
        id: id.into(),
        text: "Door door RED café_42".into(),
        tags: vec!["HOME home".into(), "door".into()],
        weight_permille: 1000,
        pinned: false,
        last_used_ms: 0,
        stability_ms: DAY_MS,
    }
}

fn query() -> RecallQuery {
    RecallQuery {
        text: "RED door 42".into(),
        tags: vec!["home".into()],
        seed: 7,
        limit: 8,
        forgetfulness_permille: 1000,
    }
}

#[test]
fn go_golden_parity() {
    let a = record("a");
    let mut b = record("b");
    b.weight_permille = 2000;
    let c = record("c");
    let records = vec![c, a, b];
    let mut q = query();
    q.forgetfulness_permille = 0;
    q.limit = 2;
    assert_eq!(
        select_recall(&records, &q, u64::MAX).unwrap(),
        vec![
            RecallHit {
                id: "b".into(),
                text: records[2].text.clone(),
                score: 10000,
                chance_ppm: PPM
            },
            RecallHit {
                id: "a".into(),
                text: records[1].text.clone(),
                score: 5000,
                chance_ppm: PPM
            },
        ]
    );
    q = query();
    assert_eq!(
        select_recall(&records, &q, 10 * DAY_MS).unwrap(),
        vec![RecallHit {
            id: "c".into(),
            text: records[0].text.clone(),
            score: 5000,
            chance_ppm: 546711
        }]
    );
    q.seed = 0;
    assert!(select_recall(&records, &q, 10 * DAY_MS).unwrap().is_empty());

    // Fixed FNV vectors tested through the public draw gate. The chosen integer
    // curve gives chance=draw and chance=draw+1, proving strict < and seed/UTF-8.
    for (seed, id, draw) in [
        (0, "a", 678636u64),
        (7, "a", 563801),
        (u64::MAX, "é", 327657),
    ] {
        let mut r = record(id);
        // Search exact elapsed thresholds using integer-only public chance.
        r.stability_ms = 1_000_000_000_000;
        for (chance, accepted) in [(draw, false), (draw + 1, true)] {
            let mut lo = 0u64;
            let mut hi = u64::MAX;
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                if chance_ppm(mid, r.stability_ms) > chance {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            assert_eq!(chance_ppm(lo, r.stability_ms), chance);
            let mut q = query();
            q.seed = seed;
            assert_eq!(
                !select_recall(&[r.clone()], &q, lo).unwrap().is_empty(),
                accepted
            );
        }
    }
}

#[test]
fn chance_extremes() {
    for (elapsed, stability, want) in [
        (0, 0, 1000000),
        (1, 0, 900000),
        (10, 1, 546711),
        (DAY_MS, DAY_MS, 900000),
        (10 * DAY_MS, DAY_MS, 546711),
        (u64::MAX, u64::MAX, 900000),
        (u64::MAX, 1, 0),
        (1, u64::MAX, 999999),
    ] {
        assert_eq!(chance_ppm(elapsed, stability), want);
    }
    let mut prior = PPM;
    for day in 0..=10 {
        let chance = chance_ppm(day * DAY_MS, DAY_MS);
        assert!(chance <= prior);
        prior = chance;
    }
    let mut r = record("promise");
    r.pinned = true;
    assert_eq!(
        select_recall(&[r.clone()], &query(), u64::MAX).unwrap()[0].chance_ppm,
        PPM
    );
    let mut q = query();
    q.text = "unrelated".into();
    q.tags.clear();
    assert!(select_recall(&[r], &q, 0).unwrap().is_empty());

    // Scaled elapsed must clamp only AFTER multiplication/division in u128.
    let mut r = record("edge");
    r.stability_ms = u64::MAX;
    let mut q = query();
    q.forgetfulness_permille = MAX_FORGETFULNESS_PERMILLE;
    assert_eq!(
        select_recall(&[r.clone()], &q, u64::MAX).unwrap()[0].chance_ppm,
        900000
    );
    q.forgetfulness_permille = 0;
    assert_eq!(
        select_recall(&[r.clone()], &q, u64::MAX).unwrap()[0].chance_ppm,
        PPM
    );
    r.stability_ms = 0;
    q.forgetfulness_permille = 1;
    assert_eq!(
        select_recall(&[r.clone()], &q, 999).unwrap()[0].chance_ppm,
        PPM
    );
    assert_eq!(select_recall(&[r], &q, 1000).unwrap()[0].chance_ppm, 900000);
}

#[test]
fn permutation_and_seed_replay() {
    // Raw UTF-8 identity: canonically equivalent strings remain separate IDs.
    let ids = ["é", "z", "e\u{301}", "a", "中"];
    let records: Vec<_> = ids.iter().map(|id| record(id)).collect();
    let before = records.clone();
    let mut q = query();
    q.forgetfulness_permille = 0;
    q.limit = 3;
    let expected = select_recall(&records, &q, u64::MAX).unwrap();
    assert_eq!(
        expected.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
        ["a", "e\u{301}", "z"]
    );
    for seed in [0, 7, u64::MAX] {
        q.seed = seed;
        q.forgetfulness_permille = 1000;
        let snapshot = q.clone();
        let first = select_recall(&records, &q, 10 * DAY_MS).unwrap();
        for shift in 0..records.len() {
            let mut permutation = records.clone();
            permutation.rotate_left(shift);
            assert_eq!(select_recall(&permutation, &q, 10 * DAY_MS).unwrap(), first);
            permutation.reverse();
            assert_eq!(select_recall(&permutation, &q, 10 * DAY_MS).unwrap(), first);
        }
        assert_eq!(q, snapshot);
    }
    assert_eq!(records, before);
    let mut detached = expected;
    detached[0].text.clear();
    q.forgetfulness_permille = 0;
    assert!(!select_recall(&records, &q, 0).unwrap()[0].text.is_empty());
}

#[test]
fn validate_unmatched_and_zero_limit() {
    let invalid: Vec<(RecallRecord, Error)> = vec![
        (
            RecallRecord {
                id: "".into(),
                ..record("x")
            },
            Error::InvalidId,
        ),
        (
            RecallRecord {
                id: "i".repeat(MAX_ID_BYTES + 1),
                ..record("x")
            },
            Error::InvalidId,
        ),
        (
            RecallRecord {
                id: "bad\u{85}".into(),
                ..record("x")
            },
            Error::InvalidId,
        ),
        (
            RecallRecord {
                id: "valid".into(),
                ..record("x")
            },
            Error::DuplicateId,
        ),
        (
            RecallRecord {
                text: "".into(),
                ..record("x")
            },
            Error::Limit("text"),
        ),
        (
            RecallRecord {
                text: "x".repeat(MAX_TEXT_BYTES + 1),
                ..record("x")
            },
            Error::Limit("text"),
        ),
        (
            RecallRecord {
                weight_permille: 0,
                ..record("x")
            },
            Error::InvalidWeight,
        ),
        (
            RecallRecord {
                weight_permille: MAX_WEIGHT_PERMILLE + 1,
                ..record("x")
            },
            Error::InvalidWeight,
        ),
        (
            RecallRecord {
                weight_permille: u32::MAX,
                ..record("x")
            },
            Error::InvalidWeight,
        ),
        (
            RecallRecord {
                last_used_ms: 1,
                ..record("x")
            },
            Error::ClockRegressed,
        ),
        (
            RecallRecord {
                pinned: true,
                last_used_ms: u64::MAX,
                ..record("x")
            },
            Error::ClockRegressed,
        ),
        (
            RecallRecord {
                tags: vec!["".into(); MAX_TAGS + 1],
                ..record("x")
            },
            Error::Limit("tags"),
        ),
        (
            RecallRecord {
                tags: vec!["x".repeat(MAX_TAG_BYTES + 1)],
                ..record("x")
            },
            Error::Limit("tag bytes"),
        ),
        (
            RecallRecord {
                tags: vec!["a b c d e f g h i".into()],
                ..record("x")
            },
            Error::Limit("tag terms"),
        ),
    ];
    for (bad, error) in invalid {
        let records = vec![record("valid"), bad];
        let before = records.clone();
        for limit in [0, MAX_HITS] {
            let mut q = query();
            q.text = "unmatched".into();
            q.tags.clear();
            q.limit = limit;
            assert_eq!(select_recall(&records, &q, 0), Err(error));
        }
        assert_eq!(records, before);
    }
    for limit in [0, MAX_HITS] {
        for (q, error) in [
            (
                RecallQuery {
                    text: "q".repeat(MAX_QUERY_BYTES + 1),
                    ..query()
                },
                Error::Limit("query"),
            ),
            (
                RecallQuery {
                    tags: vec!["".into(); MAX_TAGS + 1],
                    ..query()
                },
                Error::Limit("tags"),
            ),
            (
                RecallQuery {
                    tags: vec!["x".repeat(MAX_TAG_BYTES + 1)],
                    ..query()
                },
                Error::Limit("tag bytes"),
            ),
            (
                RecallQuery {
                    tags: vec!["a b c d e f g h i".into()],
                    ..query()
                },
                Error::Limit("tag terms"),
            ),
            (
                RecallQuery {
                    forgetfulness_permille: MAX_FORGETFULNESS_PERMILLE + 1,
                    ..query()
                },
                Error::Limit("forgetfulness"),
            ),
            (
                RecallQuery {
                    forgetfulness_permille: u32::MAX,
                    ..query()
                },
                Error::Limit("forgetfulness"),
            ),
        ] {
            let q = RecallQuery { limit, ..q };
            assert_eq!(select_recall(&[], &q, 0), Err(error));
        }
        assert_eq!(
            select_recall(
                &vec![record("x"); MAX_RECORDS + 1],
                &RecallQuery { limit, ..query() },
                0
            ),
            Err(Error::Limit("records"))
        );
    }
    for limit in [MAX_HITS + 1, usize::MAX] {
        assert_eq!(
            select_recall(&[], &RecallQuery { limit, ..query() }, 0),
            Err(Error::Limit("output"))
        );
    }
    assert!(select_recall(&[], &query(), 0).unwrap().is_empty());
    assert!(
        select_recall(
            &[record("a")],
            &RecallQuery {
                limit: 0,
                ..query()
            },
            0
        )
        .unwrap()
        .is_empty()
    );
    assert!(
        select_recall(
            &[record("a")],
            &RecallQuery {
                text: "".into(),
                tags: vec![],
                ..query()
            },
            0
        )
        .unwrap()
        .is_empty()
    );
}

#[test]
fn recall_bounds() {
    let tags: Vec<String> = ["a", "b", "c", "d", "e", "f", "g"]
        .into_iter()
        .map(str::to_owned)
        .chain(["h".repeat(MAX_TAG_BYTES)])
        .collect();
    let records: Vec<_> = (0..MAX_RECORDS)
        .map(|i| RecallRecord {
            id: format!("{i:0128}"),
            text: "x ".repeat(MAX_TEXT_BYTES / 2),
            tags: tags.clone(),
            weight_permille: MAX_WEIGHT_PERMILLE,
            last_used_ms: u64::MAX,
            stability_ms: u64::MAX,
            pinned: false,
        })
        .collect();
    let q = RecallQuery {
        text: "x ".repeat(MAX_QUERY_BYTES / 2),
        tags,
        seed: u64::MAX,
        limit: MAX_HITS,
        forgetfulness_permille: MAX_FORGETFULNESS_PERMILLE,
    };
    let hits = select_recall(&records, &q, u64::MAX).unwrap();
    assert_eq!(hits.len(), MAX_HITS);
    for (i, hit) in hits.iter().enumerate() {
        assert_eq!(hit.id, records[i].id);
        assert_eq!((hit.score, hit.chance_ppm), (1_700_000, PPM));
    }
    // Exactly the byte caps work for multi-byte Unicode, with no normalization.
    let r = RecallRecord {
        id: "é".repeat(MAX_ID_BYTES / 2),
        text: "é".repeat(MAX_TEXT_BYTES / 2),
        ..record("x")
    };
    assert!(select_recall(&[r], &q, u64::MAX).is_ok());
    // Max distinct ASCII term work and max weight remain well inside u64 scores.
    let text = (0..500)
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    let r = RecallRecord {
        text: text.clone(),
        weight_permille: MAX_WEIGHT_PERMILLE,
        ..record("x")
    };
    let q = RecallQuery {
        text,
        tags: vec![],
        ..query()
    };
    assert_eq!(select_recall(&[r], &q, 0).unwrap()[0].score, 50_000_000);
}
