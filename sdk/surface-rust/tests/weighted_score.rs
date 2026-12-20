use coglet_surface_rust::decision::{AnswerError, Escalation, Probability};
use coglet_surface_rust::score::{Score, ScoreAnswer};
use coglet_surface_rust::weighted_score::*;

const TWO: &[&str] = &["low", "high"];
const THREE: &[&str] = &["low", "mid", "high"];
const FIVE: &[&str] = &["0", "1", "2", "3", "4"];
const D2: &[(&str, u32)] = &[("low", 0), ("high", 1_000_000)];
const D3: &[(&str, u32)] = &[("low", 0), ("mid", 1_000_000), ("high", 0)];
const D5: &[(&str, u32)] = &[("0", 0), ("1", 0), ("2", 0), ("3", 0), ("4", 1_000_000)];
fn p(v: u32) -> Probability {
    Probability::new(v).unwrap()
}
fn term<'a>(id: &'a str, levels: &'a [&'a str], weight: u64) -> WeightedTerm<'a> {
    WeightedTerm {
        id,
        scale: Score::new(levels).unwrap(),
        weight,
    }
}
fn record<'a>(
    id: &'a str,
    selected: &'a str,
    distribution: &'a [(&'a str, u32)],
    confidence: u32,
) -> WeightedRecord<'a> {
    WeightedRecord {
        id,
        answer: Ok(ScoreAnswer {
            selected,
            distribution,
            confidence,
        }),
    }
}

#[test]
fn heterogeneous_scales_exact_ties_and_record_order() {
    let a = [term("a", THREE, 2), term("b", TWO, 0)];
    let b = [term("c", FIVE, 7)];
    let candidates = [
        WeightedCandidate {
            value: "first",
            terms: &a,
        },
        WeightedCandidate {
            value: "second",
            terms: &b,
        },
    ];
    let menu = WeightedScoreMenu::new(&candidates).unwrap();
    // Selected label, not distribution mode: c's distribution favors ordinal 4.
    let mut records = [
        record("c", "2", D5, 800_000),
        record("b", "low", D2, 800_000),
        record("a", "mid", D3, 800_000),
    ];
    let selected = menu.select(&records, p(800_000), p(500_000)).unwrap();
    assert_eq!((selected.index, *selected.candidate), (0, "first"));
    assert_eq!((selected.numerator, selected.denominator), (2, 4));
    records.reverse();
    assert_eq!(menu.select(&records, p(800_000), p(0)).unwrap().index, 0);
    assert!(matches!(
        menu.select(&records, p(0), p(500_001)),
        Err(WeightedError::BelowScoreThreshold)
    ));
    let reversed = [
        WeightedCandidate {
            value: "second",
            terms: &b,
        },
        WeightedCandidate {
            value: "first",
            terms: &a,
        },
    ];
    assert_eq!(
        *WeightedScoreMenu::new(&reversed)
            .unwrap()
            .select(&records, p(0), p(0))
            .unwrap()
            .candidate,
        "second"
    );
}

#[test]
fn weighted_mean_not_sum_and_no_intermediate_rounding() {
    let a = [term("a", THREE, 1), term("b", TWO, 2)];
    let b = [term("c", FIVE, 1)];
    let candidates = [
        WeightedCandidate {
            value: 1,
            terms: &a,
        },
        WeightedCandidate {
            value: 2,
            terms: &b,
        },
    ];
    let records = [
        record("a", "mid", D3, 1_000_000),
        record("b", "low", D2, 1_000_000),
        record("c", "1", D5, 1_000_000),
    ];
    let result = WeightedScoreMenu::new(&candidates)
        .unwrap()
        .select(&records, p(0), p(0))
        .unwrap();
    assert_eq!(
        (result.index, result.numerator, result.denominator),
        (1, 1, 4)
    );
}

#[test]
fn zero_and_maximum_weights_and_checked_bounds() {
    let t = [term("q", TWO, MAX_WEIGHT)];
    let c = [WeightedCandidate {
        value: (),
        terms: &t,
    }];
    let records = [record("q", "high", D2, 1_000_000)];
    let menu = WeightedScoreMenu::new(&c).unwrap();
    let result = menu.select(&records, p(1_000_000), p(1_000_000)).unwrap();
    assert_eq!(
        (result.numerator, result.denominator),
        (MAX_WEIGHT, MAX_WEIGHT)
    );
    let zero = [term("q", TWO, 0)];
    assert!(matches!(
        WeightedScoreMenu::new(&[WeightedCandidate {
            value: (),
            terms: &zero
        }]),
        Err(ConfigError::ZeroTotalWeight)
    ));
    let oversized = [term("q", TWO, u64::MAX)];
    assert!(matches!(
        WeightedScoreMenu::new(&[WeightedCandidate {
            value: (),
            terms: &oversized
        }]),
        Err(ConfigError::Weight)
    ));
    let sum = [term("q", TWO, MAX_WEIGHT), term("r", TWO, 1)];
    assert!(matches!(
        WeightedScoreMenu::new(&[WeightedCandidate {
            value: (),
            terms: &sum
        }]),
        Err(ConfigError::ArithmeticOverflow)
    ));
    let product = [term("q", THREE, MAX_WEIGHT)];
    assert!(matches!(
        WeightedScoreMenu::new(&[WeightedCandidate {
            value: (),
            terms: &product
        }]),
        Err(ConfigError::ArithmeticOverflow)
    ));
}

#[test]
fn incomplete_duplicate_unknown_and_oversized_records_refuse() {
    let t = [term("q", TWO, 1), term("r", TWO, 1)];
    let c = [WeightedCandidate {
        value: (),
        terms: &t,
    }];
    let menu = WeightedScoreMenu::new(&c).unwrap();
    let q = record("q", "low", D2, 1_000_000);
    assert!(matches!(
        menu.select(&[q], p(0), p(0)),
        Err(WeightedError::AnswerCount)
    ));
    assert!(matches!(
        menu.select(&[q, q], p(0), p(0)),
        Err(WeightedError::DuplicateAnswer)
    ));
    assert!(matches!(
        menu.select(&[q, record("x", "low", D2, 1_000_000)], p(0), p(0)),
        Err(WeightedError::Coverage)
    ));
    assert!(matches!(
        menu.select(&[q; 256], p(0), p(0)),
        Err(WeightedError::AnswerCount)
    ));
    assert!(matches!(
        menu.select(&[q, record("", "low", D2, 0)], p(0), p(0)),
        Err(WeightedError::Name)
    ));
}

#[test]
fn backend_malformed_unoffered_and_confidence_are_distinct() {
    let a = [term("q", TWO, 1)];
    let b = [term("r", TWO, 0), term("s", TWO, 1)];
    let c = [
        WeightedCandidate {
            value: (),
            terms: &a,
        },
        WeightedCandidate {
            value: (),
            terms: &b,
        },
    ];
    let menu = WeightedScoreMenu::new(&c).unwrap();
    let mut records = [
        record("q", "high", D2, 1_000_000),
        record("r", "low", D2, 0),
        record("s", "low", D2, 1_000_000),
    ];
    assert!(matches!(
        menu.select(&records, p(1), p(0)),
        Err(WeightedError::Answer(Escalation::LowConfidence))
    ));
    assert!(menu.select(&records, p(0), p(0)).is_ok());
    records[2].answer = Err(AnswerError::Backend);
    assert!(matches!(
        menu.select(&records, p(1), p(0)),
        Err(WeightedError::Answer(Escalation::Backend))
    ));
    records[2].answer = Err(AnswerError::Malformed);
    assert!(matches!(
        menu.select(&records, p(1), p(0)),
        Err(WeightedError::Answer(Escalation::Malformed))
    ));
    records[2] = record("s", "unknown", D2, 1_000_000);
    assert!(matches!(
        menu.select(&records, p(1), p(0)),
        Err(WeightedError::Answer(Escalation::UnofferedChoice))
    ));
    for (dist, confidence) in [
        (&D2[..1], 0),
        (D2, 1_000_001),
        (&[("low", 1_000_000), ("low", 0)][..], 0),
        (&[("low", 0), ("high", 999_999)][..], 0),
    ] {
        records[2] = record("s", "high", dist, confidence);
        assert!(matches!(
            menu.select(&records, p(1), p(0)),
            Err(WeightedError::Answer(Escalation::Malformed))
        ));
    }
}

#[test]
fn menu_configuration_boundaries_and_global_ids() {
    let empty: [WeightedCandidate<'_, ()>; 0] = [];
    assert!(matches!(
        WeightedScoreMenu::new(&empty),
        Err(ConfigError::CandidateCount)
    ));
    assert!(matches!(
        WeightedScoreMenu::new(&[WeightedCandidate {
            value: (),
            terms: &[]
        }]),
        Err(ConfigError::TermCount)
    ));
    for id in ["".to_string(), "x".repeat(1025)] {
        let t = [term(&id, TWO, 1)];
        assert!(matches!(
            WeightedScoreMenu::new(&[WeightedCandidate {
                value: (),
                terms: &t
            }]),
            Err(ConfigError::Name)
        ));
    }
    let t = [term("q", TWO, 1)];
    let duplicate = [
        WeightedCandidate {
            value: (),
            terms: &t,
        },
        WeightedCandidate {
            value: (),
            terms: &t,
        },
    ];
    assert!(matches!(
        WeightedScoreMenu::new(&duplicate),
        Err(ConfigError::DuplicateId)
    ));
    let ids: Vec<_> = (0..256).map(|i| format!("q{i}")).collect();
    let terms: Vec<_> = ids.iter().map(|id| term(id, TWO, 1)).collect();
    let candidates: Vec<_> = terms
        .iter()
        .map(|t| WeightedCandidate {
            value: (),
            terms: std::slice::from_ref(t),
        })
        .collect();
    assert!(WeightedScoreMenu::new(&candidates[..255]).is_ok());
    assert!(matches!(
        WeightedScoreMenu::new(&candidates),
        Err(ConfigError::CandidateCount)
    ));
    assert!(matches!(
        WeightedScoreMenu::new(&[WeightedCandidate {
            value: (),
            terms: &terms
        }]),
        Err(ConfigError::TermCount)
    ));
    let records: Vec<_> = ids[..255]
        .iter()
        .map(|id| record(id, "high", D2, 1_000_000))
        .collect();
    assert_eq!(
        WeightedScoreMenu::new(&candidates[..255])
            .unwrap()
            .select(&records, p(0), p(0))
            .unwrap()
            .index,
        0
    );
}

#[test]
fn maximum_scale_and_lcm_overflow() {
    let labels: Vec<_> = (0..255).map(|i| i.to_string()).collect();
    let levels: Vec<_> = labels.iter().map(String::as_str).collect();
    let t = [term("q", &levels, 1)];
    let c = [WeightedCandidate {
        value: (),
        terms: &t,
    }];
    let distribution: Vec<_> = levels
        .iter()
        .enumerate()
        .map(|(i, l)| (*l, if i == 254 { 1_000_000 } else { 0 }))
        .collect();
    let records = [record("q", levels[254], &distribution, 1_000_000)];
    let r = WeightedScoreMenu::new(&c)
        .unwrap()
        .select(&records, p(0), p(1_000_000))
        .unwrap();
    assert_eq!((r.numerator, r.denominator), (254, 254));
    let lengths = [32, 38, 42, 44, 48, 54, 60, 62, 68, 72, 74];
    let ids: Vec<_> = lengths.iter().map(|n| format!("p{n}")).collect();
    let terms: Vec<_> = lengths
        .iter()
        .zip(&ids)
        .map(|(n, id)| term(id, &levels[..*n], 1))
        .collect();
    assert!(matches!(
        WeightedScoreMenu::new(&[WeightedCandidate {
            value: (),
            terms: &terms
        }]),
        Err(ConfigError::ArithmeticOverflow)
    ));
}
