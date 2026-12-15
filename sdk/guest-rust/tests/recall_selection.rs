use coglet_guest_rust::recall_selection::*;

#[test]
fn hand_checked_cross_language_curve_vectors() {
    // Same fixed vectors as the Python/Go lexical helpers. Independently checked:
    // 81/(81+19)=.81 -> .9; 81/(81+190)=81/271 -> .546711...
    for (t, s, expected) in [
        (0, 0, PPM),
        (1, 0, 900000),
        (DAY_MS, DAY_MS, 900000),
        (10 * DAY_MS, DAY_MS, 546711),
        (10 * DAY_MS, 4 * DAY_MS, 793945),
        (u64::MAX, 0, 0),
        (u64::MAX, u64::MAX, 900000),
    ] {
        assert_eq!(chance_ppm(t, s), expected);
    }
    let curve: Vec<_> = (0..=10).map(|d| chance_ppm(d * DAY_MS, DAY_MS)).collect();
    assert!(curve.windows(2).all(|w| w[0] >= w[1]));
}

#[test]
fn cross_language_rank_seed_and_replay_vectors() {
    let mut records = vec![
        Record {
            tags: &["Work-plan"],
            ..Record::new("a", "BLUE blue notebook")
        },
        Record {
            tags: &["work"],
            weight_permille: 2000,
            stability_ms: 2 * DAY_MS,
            ..Record::new("b", "blue tea")
        },
        Record {
            pinned: true,
            ..Record::new("c", "notebook")
        },
        Record::new("é", "blue notebook"),
        Record {
            pinned: true,
            ..Record::new("z", "irrelevant")
        },
    ];
    // Scores by hand: b=(1000+2000)*2=6000; é=2000; c=1000.
    // Fixed draws decide admission, never the tie order or score.
    for (seed, expected) in [
        (
            0,
            vec![("b", 6000, 678400), ("é", 2000, 546711), ("c", 1000, PPM)],
        ),
        (
            1,
            vec![("b", 6000, 678400), ("é", 2000, 546711), ("c", 1000, PPM)],
        ),
        (7, vec![("c", 1000, PPM)]),
        (42, vec![("b", 6000, 678400), ("c", 1000, PPM)]),
        (u64::MAX, vec![("é", 2000, 546711), ("c", 1000, PPM)]),
    ] {
        let q = Query {
            tags: &["work"],
            ..Query::new("BLUE notebook", 10 * DAY_MS, seed)
        };
        let before = records.clone();
        let hits = select(&records, &q).unwrap();
        assert_eq!(
            hits.iter()
                .map(|h| (h.id, h.score, h.chance_ppm))
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(records, before);
        records.reverse();
        assert_eq!(select(&records, &q).unwrap(), hits);
        assert_eq!(select(&records, &q).unwrap(), hits);
    }
}

#[test]
fn pinned_never_fades_stable_utf8_ties_and_top_k() {
    let records: Vec<_> = ["é", "z", "b", "a"]
        .into_iter()
        .map(|id| Record {
            pinned: true,
            stability_ms: 0,
            ..Record::new(id, "blue")
        })
        .collect();
    for seed in [0, 7, u64::MAX] {
        let q = Query {
            limit: 2,
            ..Query::new("blue", u64::MAX, seed)
        };
        let hits = select(&records, &q).unwrap();
        assert_eq!(hits.iter().map(|h| h.id).collect::<Vec<_>>(), ["a", "b"]);
        assert!(hits.iter().all(|h| h.chance_ppm == PPM));
        assert!(
            select(
                &records,
                &Query {
                    text: "unrelated",
                    ..q
                }
            )
            .unwrap()
            .is_empty()
        );
    }
}

#[test]
fn ascii_terms_tag_sets_and_integer_weight() {
    let records = [Record {
        tags: &["Work-plan", "WORK"],
        weight_permille: 1,
        ..Record::new("id", "Blue_BLUE café İ K k")
    }];
    let q = Query {
        tags: &["plan WORK work"],
        ..Query::new("BLUE café İ K", 0, 0)
    };
    assert_eq!(select(&records, &q).unwrap()[0].score, 6);
    assert!(
        select(&[Record::new("x", "İ K")], &Query::new("i k", 0, 0))
            .unwrap()
            .is_empty()
    );
    let tags = [Record {
        tags: &["a-b"],
        ..Record::new("x", "absent")
    }];
    assert_eq!(
        select(
            &tags,
            &Query {
                tags: &["A b"],
                ..Query::new("", 0, 0)
            }
        )
        .unwrap()[0]
            .score,
        4000
    );
}

fn refuses_unchanged(records: &[Record<'_>], query: &Query<'_>) -> Error {
    let before = records.to_vec();
    let q_before = *query;
    let error = select(records, query).unwrap_err();
    assert_eq!(records, before);
    assert_eq!(*query, q_before);
    error
}

#[test]
fn empty_zero_k_still_validates_all_records_and_tags() {
    let q = Query {
        limit: 0,
        ..Query::new("blue", 0, 0)
    };
    assert!(select(&[], &q).unwrap().is_empty());
    assert!(select(&[Record::new("x", "blue")], &q).unwrap().is_empty());
    let bad = [
        Record::new("ok", "blue"),
        Record {
            weight_permille: 0,
            ..Record::new("bad", "absent")
        },
    ];
    assert_eq!(refuses_unchanged(&bad, &q), Error::Invalid("weight"));
    let bad_tags = [Record {
        tags: &["a b c d e f g h i"],
        ..Record::new("x", "absent")
    }];
    assert_eq!(refuses_unchanged(&bad_tags, &q), Error::Limit("tag terms"));
    assert_eq!(
        refuses_unchanged(
            &[],
            &Query {
                tags: &["a b c d e f g h i"],
                ..q
            }
        ),
        Error::Limit("tag terms")
    );
}

#[test]
fn maximum_record_query_output_bounds_and_over_limits() {
    let ids: Vec<_> = (0..MAX_RECORDS).map(|i| format!("{i:0128}")).collect();
    let text = "x".repeat(MAX_TEXT_BYTES);
    let tag = "t".repeat(MAX_TAG_BYTES);
    let tags = [tag.as_str(); MAX_TAGS];
    let mut records: Vec<_> = ids
        .iter()
        .map(|id| Record {
            pinned: true,
            tags: &tags,
            weight_permille: 100000,
            ..Record::new(id, &text)
        })
        .collect();
    let query_text = "x".repeat(MAX_QUERY_BYTES);
    let q = Query {
        tags: &tags,
        ..Query::new(&query_text, 0, 0)
    };
    let hits = select(&records, &q).unwrap();
    assert_eq!(hits.len(), MAX_HITS);
    assert_eq!(
        hits.iter()
            .map(|h| h.id.len() + h.text.len())
            .sum::<usize>(),
        MAX_OUTPUT_TEXT_BYTES
    );
    assert_eq!(
        refuses_unchanged(
            &records,
            &Query {
                limit: MAX_HITS + 1,
                ..q
            }
        ),
        Error::Limit("hits")
    );
    records.push(Record::new("extra", "x"));
    assert_eq!(refuses_unchanged(&records, &q), Error::Limit("records"));
    let over_query = "x".repeat(MAX_QUERY_BYTES + 1);
    assert_eq!(
        refuses_unchanged(
            &[],
            &Query {
                text: &over_query,
                ..q
            }
        ),
        Error::Limit("query")
    );
    assert_eq!(
        refuses_unchanged(
            &[],
            &Query {
                tags: &["x"; 9],
                ..q
            }
        ),
        Error::Limit("tags")
    );
    let over_tag = "é".repeat(65);
    assert_eq!(
        refuses_unchanged(
            &[],
            &Query {
                tags: &[&over_tag],
                ..q
            }
        ),
        Error::Limit("tags")
    );
    assert_eq!(
        refuses_unchanged(
            &[Record {
                tags: &[&over_tag],
                ..Record::new("x", "blue")
            }],
            &q
        ),
        Error::Limit("tags")
    );
}

#[test]
fn invalid_duplicate_ids_ranges_and_backwards_time_refuse() {
    let long_id = "é".repeat(65);
    let long_text = "x".repeat(MAX_TEXT_BYTES + 1);
    let q = Query {
        limit: 0,
        ..Query::new("blue", 0, 0)
    };
    for id in ["", "x\0", "\u{7f}", "\u{85}", long_id.as_str()] {
        assert_eq!(
            refuses_unchanged(&[Record::new(id, "blue")], &q),
            Error::Invalid("id")
        );
    }
    for text in ["", long_text.as_str()] {
        assert_eq!(
            refuses_unchanged(&[Record::new("x", text)], &q),
            Error::Invalid("text")
        );
    }
    let x = Record::new("x", "blue");
    assert_eq!(refuses_unchanged(&[x, x], &q), Error::DuplicateId);
    for weight in [0, 100001, u32::MAX] {
        assert_eq!(
            refuses_unchanged(
                &[Record {
                    weight_permille: weight,
                    ..x
                }],
                &q
            ),
            Error::Invalid("weight")
        );
    }
    assert_eq!(
        refuses_unchanged(
            &[],
            &Query {
                forgetfulness_permille: 1000001,
                ..q
            }
        ),
        Error::Invalid("forgetfulness")
    );
    assert_eq!(
        refuses_unchanged(
            &[Record {
                pinned: true,
                last_used_ms: 1,
                ..x
            }],
            &q
        ),
        Error::ClockRegressed
    );
    assert_eq!(
        refuses_unchanged(
            &[Record {
                tags: &["x"; 9],
                ..x
            }],
            &q
        ),
        Error::Limit("tags")
    );
}

#[test]
fn extreme_arithmetic_overflow_refusal_and_frozen_time() {
    let record = Record {
        weight_permille: 100000,
        stability_ms: u64::MAX,
        ..Record::new("x", "blue")
    };
    let q = Query::new("blue", u64::MAX, 0);
    let hit = select(&[record], &q).unwrap()[0];
    assert_eq!((hit.score, hit.chance_ppm), (100000, 900000));
    for pinned in [false, true] {
        let overflow = Query {
            limit: 0,
            forgetfulness_permille: 1000000,
            ..q
        };
        assert_eq!(
            refuses_unchanged(&[Record { pinned, ..record }], &overflow),
            Error::Overflow
        );
    }
    let frozen = select(
        &[Record {
            stability_ms: 0,
            ..record
        }],
        &Query {
            forgetfulness_permille: 0,
            ..q
        },
    )
    .unwrap();
    assert_eq!(frozen[0].chance_ppm, PPM);
    // Largest possible term count and weight remain far below u64 score bounds.
    let many = (0..400).map(|i| format!("{i} ")).collect::<String>();
    let hits = select(
        &[Record {
            pinned: true,
            weight_permille: 100000,
            ..Record::new("many", &many)
        }],
        &Query::new(&many, 0, 0),
    )
    .unwrap();
    assert_eq!(hits[0].score, 40_000_000);
}

#[test]
fn caller_planning_context_example_runs() {
    // Exercise the same caller-owned context builder as the public example.
    planning_example::main();
}
#[allow(dead_code)]
mod planning_example {
    include!("../examples/recall_selection.rs");
}
