use coglet_surface_rust::calibration_records::{Collector, Error, Identity, Label, MAX_RECORDS};
use coglet_surface_rust::decision::{AnswerError, ChoiceAnswer};
use coglet_surface_rust::score::{Score, ScoreAnswer};

fn identity() -> Identity {
    Identity {
        scope: "caller/α".into(),
        question: "route".into(),
        version: "v1".into(),
    }
}
fn collector(cap: usize) -> Collector {
    Collector::new(&identity().scope, cap).unwrap()
}
fn choice(c: &mut Collector, id: &str) -> Result<(), Error> {
    c.record_choice(
        id,
        &identity(),
        "journal:1",
        &[("yes", ()), ("no", ())],
        Ok(ChoiceAnswer {
            choice: "yes",
            confidence: 0,
            probabilities: &[("yes", 100_000), ("no", 900_000)],
        }),
    )
}
fn join(c: &mut Collector, id: &str, oid: &str) -> Result<(), Error> {
    c.join(
        id,
        &identity(),
        oid,
        "caller:observed",
        Label::Choice { label: "no".into() },
    )
}
fn complete() -> Collector {
    let mut c = collector(8);
    choice(&mut c, "decision:1").unwrap();
    join(&mut c, "decision:1", "outcome:1").unwrap();
    c
}

#[test]
fn record_join_export_import_retains_exact_provenance_and_types() {
    let mut c = complete();
    let levels = ["cold", "warm", "hot"];
    let score = Score::new(&levels).unwrap();
    c.record_score(
        "decision:0",
        &identity(),
        "journal:2",
        &score,
        Ok(ScoreAnswer {
            selected: "warm",
            confidence: 123_456,
            distribution: &[("hot", 900_000), ("warm", 100_000), ("cold", 0)],
        }),
    )
    .unwrap();
    assert_eq!(c.export(), Err(Error::Incomplete));
    c.join(
        "decision:0",
        &identity(),
        "outcome:0",
        "human:corrected",
        Label::Score {
            label: "hot".into(),
        },
    )
    .unwrap();
    let bytes = c.export().unwrap();
    let text = std::str::from_utf8(&bytes).unwrap();
    assert!(text.find("decision:0").unwrap() < text.find("decision:1").unwrap());
    assert!(text.contains("\"confidence\":0"));
    assert!(text.contains("\"confidence\":123456"));
    assert!(text.contains("journal:2") && text.contains("human:corrected"));
    let mut imported = collector(8);
    imported.import(&bytes).unwrap();
    assert_eq!(imported.export().unwrap(), bytes);
    // Repeat is refused, not overwritten or treated as idempotent.
    assert_eq!(imported.import(&bytes), Err(Error::Duplicate));
    assert_eq!(imported.export().unwrap(), bytes);
}

#[test]
fn joins_are_explicit_exact_and_atomic() {
    let mut c = complete();
    let before = c.export().unwrap();
    assert_eq!(join(&mut c, "missing", "o2"), Err(Error::MissingDecision));
    assert_eq!(join(&mut c, "decision:1", "o2"), Err(Error::Duplicate));
    for identity in [
        Identity {
            scope: "other".into(),
            ..identity()
        },
        Identity {
            question: "Route".into(),
            ..identity()
        },
        Identity {
            version: "v2".into(),
            ..identity()
        },
    ] {
        assert_eq!(
            c.join(
                "decision:1",
                &identity,
                "o2",
                "source",
                Label::Choice {
                    label: "yes".into()
                }
            ),
            Err(Error::Mismatch)
        );
    }
    assert_eq!(c.export().unwrap(), before);
    choice(&mut c, "decision:2").unwrap();
    assert_eq!(
        join(&mut c, "decision:2", "outcome:1"),
        Err(Error::Duplicate)
    );
    assert_eq!(
        c.join(
            "decision:2",
            &identity(),
            "o2",
            "source",
            Label::Score {
                label: "yes".into()
            }
        ),
        Err(Error::Mismatch)
    );
    assert_eq!(
        c.join(
            "decision:2",
            &identity(),
            "o2",
            "source",
            Label::Choice {
                label: "unknown".into()
            }
        ),
        Err(Error::Mismatch)
    );
    assert_eq!(c.export(), Err(Error::Incomplete));
    join(&mut c, "decision:2", "o2").unwrap();
    assert_eq!(c.len(), 2);
}

#[test]
fn duplicate_decisions_capacity_identity_and_backend_refusals() {
    assert!(matches!(Collector::new("s", 0), Err(Error::Limit)));
    assert!(matches!(
        Collector::new("s", MAX_RECORDS + 1),
        Err(Error::Limit)
    ));
    assert!(matches!(Collector::new("", 1), Err(Error::Identity)));
    assert!(matches!(
        Collector::new(&"é".repeat(129), 1),
        Err(Error::Identity)
    ));
    let mut c = collector(1);
    choice(&mut c, "decision:1").unwrap();
    assert_eq!(choice(&mut c, "decision:1"), Err(Error::Duplicate));
    assert_eq!(choice(&mut c, "decision:2"), Err(Error::Limit));
    assert_eq!(c.len(), 1);
    let mut c = collector(8);
    for error in [AnswerError::Backend, AnswerError::Malformed] {
        assert_eq!(
            c.record_choice("id", &identity(), "ref", &[("a", 1), ("b", 2)], Err(error)),
            Err(Error::Malformed)
        );
    }
    for id in ["".to_owned(), "x".repeat(257), "é".repeat(129)] {
        assert_eq!(choice(&mut c, &id), Err(Error::Identity));
    }
    assert!(c.is_empty());
    let exact = "é".repeat(128);
    choice(&mut c, &exact).unwrap();
    join(&mut c, &exact, "outcome").unwrap();
    assert!(c.export().is_ok());
}

#[test]
fn malformed_answers_do_not_create_records() {
    let mut c = collector(8);
    for (selected, mass, confidence) in [
        ("a", 999_999, 0),
        ("unknown", 1_000_000, 0),
        ("a", 1_000_001, 0),
        ("a", 1_000_000, 1_000_001),
    ] {
        assert_eq!(
            c.record_choice(
                "id",
                &identity(),
                "source",
                &[("a", 1), ("b", 2)],
                Ok(ChoiceAnswer {
                    choice: selected,
                    confidence,
                    probabilities: &[("a", mass), ("b", 0)]
                })
            ),
            Err(Error::Malformed)
        );
    }
    assert_eq!(
        c.record_choice(
            "id",
            &identity(),
            "source",
            &[("a", 1), ("b", 2)],
            Ok(ChoiceAnswer {
                choice: "a",
                confidence: 1,
                probabilities: &[("a", 500_000), ("a", 500_000)]
            })
        ),
        Err(Error::Malformed)
    );
    assert!(c.is_empty());
}

#[test]
fn strict_import_refuses_unknown_missing_partial_numeric_and_tampered_rows_atomically() {
    let bytes = complete().export().unwrap();
    let text = String::from_utf8(bytes.clone()).unwrap();
    let mut target = collector(8);
    let empty = target.export().unwrap();
    let corruptions = vec![
        "{".into(), "[]".into(), format!("{text}\n"),
        text.replacen("\"format\":1", "\"format\":true", 1),
        text.replacen("\"confidence\":0", "\"confidence\":true", 1),
        text.replacen("\"confidence\":0", "\"confidence\":-1", 1),
        text.replacen("\"confidence\":0", "\"confidence\":1.0", 1),
        text.replacen("\"confidence\":0", "\"confidence\":NaN", 1),
        text.replacen("\"confidence\":0", "\"confidence\":1e999", 1),
        text.replacen("\"confidence\":0", "\"confidence\":1000001", 1),
        text.replacen("\"confidence\":0", "\"confidence\":0,\"extra\":1", 1),
        text.replacen("\"confidence\":0", "\"confidence\":0,\"confidence\":0", 1),
        text.replacen("\"confidence\":0", "\"extra\":0", 1),
        text.replacen("\"version\":\"v1\"", "\"version\":\"v1\",\"extra\":0", 1),
        text.replacen("\"kind\":\"choice\",\"label\"", "\"kind\":\"score\",\"label\"", 1),
        text.replacen("\"label\":\"no\"", "\"label\":\"absent\"", 1),
        text.replacen("100000", "100001", 1),
        text.replacen("\"selected\":\"yes\"", "\"selected\":\"absent\"", 1),
        text.replacen("\"outcome\":{\"outcome_id\":\"outcome:1\",\"source\":\"caller:observed\",\"label\":{\"kind\":\"choice\",\"label\":\"no\"}}", "\"outcome\":null", 1),
    ];
    for bad in corruptions {
        assert_ne!(bad, text, "test mutation must change bytes");
        assert!(target.import(bad.as_bytes()).is_err(), "accepted {bad}");
        assert_eq!(target.export().unwrap(), empty);
    }
    target.import(&bytes).unwrap();
    assert_eq!(target.export().unwrap(), bytes);
}

#[test]
fn late_conflict_and_overlimit_import_do_not_commit_earlier_rows() {
    let mut source = complete();
    choice(&mut source, "decision:0").unwrap();
    join(&mut source, "decision:0", "outcome:0").unwrap();
    let bytes = source.export().unwrap();
    let mut target = complete();
    let before = target.export().unwrap();
    assert_eq!(target.import(&bytes), Err(Error::Duplicate));
    assert_eq!(target.export().unwrap(), before);
    let mut target = collector(1);
    let before = target.export().unwrap();
    assert_eq!(target.import(&bytes), Err(Error::Limit));
    assert_eq!(target.export().unwrap(), before);
    assert_eq!(
        target.import(&vec![b' '; 8 * 1024 * 1024 + 1]),
        Err(Error::Limit)
    );
    assert_eq!(target.export().unwrap(), before);
}

#[test]
fn retained_byte_limit_and_join_growth_refuse_atomically() {
    let labels: Vec<String> = (0..255)
        .map(|i| format!("{i:03}{}", "x".repeat(1021)))
        .collect();
    let names: Vec<&str> = labels.iter().map(String::as_str).collect();
    let scale = Score::new(&names).unwrap();
    let distribution: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, s)| (*s, if i == 0 { 1_000_000 } else { 0 }))
        .collect();
    let mut c = collector(40);
    let mut refused = false;
    for i in 0..40 {
        let before_len = c.len();
        let before = c.export().unwrap();
        match c.record_score(
            &format!("d{i:02}"),
            &identity(),
            "source",
            &scale,
            Ok(ScoreAnswer {
                selected: names[0],
                confidence: 1,
                distribution: &distribution,
            }),
        ) {
            Ok(()) => c
                .join(
                    &format!("d{i:02}"),
                    &identity(),
                    &format!("o{i:02}"),
                    "source",
                    Label::Score {
                        label: names[1].into(),
                    },
                )
                .unwrap(),
            Err(Error::Limit) => {
                assert_eq!(c.len(), before_len);
                assert_eq!(c.export().unwrap(), before);
                refused = true;
                break;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(refused);
    let bytes = c.export().unwrap();
    let mut replay = collector(40);
    replay.import(&bytes).unwrap();
    assert_eq!(replay.export().unwrap(), bytes);
}

#[test]
fn identities_are_not_normalized_and_menu_payloads_need_no_traits() {
    struct Opaque;
    let mut c = collector(8);
    for (id, outcome) in [("é", "o1"), ("e\u{301}", "o2")] {
        c.record_choice(
            id,
            &identity(),
            "source",
            &[("a", Opaque), ("b", Opaque)],
            Ok(ChoiceAnswer {
                choice: "a",
                confidence: 1_000_000,
                probabilities: &[("a", 500_000), ("b", 500_000)],
            }),
        )
        .unwrap();
        c.join(
            id,
            &identity(),
            outcome,
            "source",
            Label::Choice { label: "b".into() },
        )
        .unwrap();
    }
    let mut replay = collector(8);
    replay.import(&c.export().unwrap()).unwrap();
    assert_eq!(replay.len(), 2);
}
