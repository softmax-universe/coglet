use coglet_guest_rust::decision::{AnswerError, Probability, SCALE};
use coglet_guest_rust::score::{OrderedScore, ScoreAnswer, ScoreFallback};
use coglet_guest_rust::weighted_score::*;
use std::cmp::Ordering;

const TWO: [(&str, ()); 2] = [("low", ()), ("high", ())];
const THREE: [(&str, ()); 3] = [("bad", ()), ("ok", ()), ("good", ())];
const FOUR: [(&str, ()); 4] = [("0", ()), ("1", ()), ("2", ()), ("3", ())];
const P2: [(&str, u32); 2] = [("high", 0), ("low", SCALE)];
const P3: [(&str, u32); 3] = [("good", 0), ("bad", 0), ("ok", SCALE)];
const P4: [(&str, u32); 4] = [("0", SCALE), ("1", 0), ("2", 0), ("3", 0)];

fn term<'a>(
    name: &'a str,
    scale: &'a OrderedScore<'a, ()>,
    weight: u64,
    direction: Direction,
) -> Term<'a, ()> {
    Term {
        name,
        scale,
        weight,
        direction,
        threshold: Probability::new(800_000).unwrap(),
    }
}
fn answer<'a>(name: &'a str, ordinal: usize, probabilities: &'a [(&'a str, u32)]) -> Answer<'a> {
    Answer {
        name,
        answer: Ok(ScoreAnswer {
            ordinal,
            probabilities,
            confidence: 800_000,
        }),
    }
}

#[test]
fn heterogeneous_scales_normalize_selected_ordinal_not_distribution_or_confidence() {
    let two = OrderedScore::new(&TWO).unwrap();
    let three = OrderedScore::new(&THREE).unwrap();
    let terms = [
        term("quality", &two, 1, Direction::Higher),
        term("cost", &three, 3, Direction::Lower),
    ];
    let answers = [answer("cost", 1, &P3), answer("quality", 1, &P2)];
    let score = compose(&terms, &answers).unwrap();
    assert_eq!(
        (
            score.numerator(),
            score.weight_sum(),
            score.millionths_floor()
        ),
        (2_500_000, 4, 625_000)
    );
    let reversed = [answers[1], answers[0]];
    assert_eq!(compose(&terms, &reversed), Ok(score));
}

#[test]
fn normalization_floors_then_reverses_with_exact_endpoints() {
    let scale = OrderedScore::new(&FOUR).unwrap();
    for direction in [Direction::Higher, Direction::Lower] {
        let terms = [term("x", &scale, 1, direction)];
        let expected = if direction == Direction::Higher {
            [0, 333_333, 666_666, SCALE]
        } else {
            [SCALE, 666_667, 333_334, 0]
        };
        for (ordinal, value) in expected.into_iter().enumerate() {
            assert_eq!(
                compose(&terms, &[answer("x", ordinal, &P4)])
                    .unwrap()
                    .millionths_floor(),
                value
            );
        }
    }
}

#[test]
fn refusals_validate_zero_weight_terms_and_inclusive_threshold() {
    let scale = OrderedScore::new(&TWO).unwrap();
    let terms = [
        term("x", &scale, 1, Direction::Higher),
        term("zero", &scale, 0, Direction::Higher),
    ];
    let good = answer("x", 1, &P2);
    for (input, expected) in [
        (Err(AnswerError::Backend), ScoreFallback::Backend),
        (Err(AnswerError::Malformed), ScoreFallback::Malformed),
        (
            Ok(ScoreAnswer {
                ordinal: 0,
                probabilities: &P2,
                confidence: 799_999,
            }),
            ScoreFallback::LowConfidence,
        ),
        (
            Ok(ScoreAnswer {
                ordinal: 2,
                probabilities: &P2,
                confidence: SCALE,
            }),
            ScoreFallback::Malformed,
        ),
        (
            Ok(ScoreAnswer {
                ordinal: 0,
                probabilities: &P2,
                confidence: SCALE + 1,
            }),
            ScoreFallback::Malformed,
        ),
    ] {
        assert_eq!(
            compose(
                &terms,
                &[
                    good,
                    Answer {
                        name: "zero",
                        answer: input
                    }
                ]
            ),
            Err(Error::Refused(expected))
        );
    }
    assert!(compose(&terms, &[good, answer("zero", 0, &P2)]).is_ok());
}

#[test]
fn malformed_distributions_never_produce_partial_scores() {
    let scale = OrderedScore::new(&TWO).unwrap();
    let terms = [term("x", &scale, 1, Direction::Higher)];
    for probabilities in [
        vec![("low", SCALE)],
        vec![("low", SCALE), ("low", 0)],
        vec![("low", SCALE), ("unknown", 0)],
        vec![("low", SCALE - 1), ("high", 0)],
        vec![("low", SCALE), ("high", 1)],
        vec![("low", u32::MAX), ("high", 0)],
        vec![("low", SCALE); 256],
    ] {
        assert_eq!(
            compose(&terms, &[answer("x", 0, &probabilities)]),
            Err(Error::Refused(ScoreFallback::Malformed))
        );
    }
}

#[test]
fn coverage_names_duplicates_and_zero_weights_refuse() {
    let scale = OrderedScore::new(&TWO).unwrap();
    let terms = [
        term("x", &scale, 1, Direction::Higher),
        term("y", &scale, 1, Direction::Higher),
    ];
    assert_eq!(
        compose(&terms, &[answer("x", 0, &P2)]),
        Err(Error::Coverage)
    );
    assert_eq!(
        compose(&terms, &[answer("x", 0, &P2), answer("z", 0, &P2)]),
        Err(Error::Coverage)
    );
    assert_eq!(
        compose(&terms, &[answer("x", 0, &P2), answer("x", 0, &P2)]),
        Err(Error::Duplicate)
    );
    let duplicate = [
        term("x", &scale, 1, Direction::Higher),
        term("x", &scale, 1, Direction::Higher),
    ];
    assert_eq!(
        compose(&duplicate, &[answer("x", 0, &P2), answer("y", 0, &P2)]),
        Err(Error::Duplicate)
    );
    for name in ["".to_owned(), "é".repeat(513)] {
        assert_eq!(
            compose(
                &[term(&name, &scale, 1, Direction::Higher)],
                &[answer(&name, 0, &P2)]
            ),
            Err(Error::Name)
        );
        assert_eq!(
            compose(
                &[term("x", &scale, 1, Direction::Higher)],
                &[answer(&name, 0, &P2)]
            ),
            Err(Error::Name)
        );
    }
    assert_eq!(
        compose(
            &[term("x", &scale, 0, Direction::Higher)],
            &[answer("x", 0, &P2)]
        ),
        Err(Error::ZeroWeights)
    );
}

#[test]
fn checked_weight_sum_product_and_numerator_overflow() {
    let scale = OrderedScore::new(&TWO).unwrap();
    let a = [answer("x", 0, &P2), answer("y", 0, &P2)];
    assert_eq!(
        compose(
            &[
                term("x", &scale, u64::MAX, Direction::Higher),
                term("y", &scale, 1, Direction::Higher)
            ],
            &a
        ),
        Err(Error::Overflow)
    );
    assert_eq!(
        compose(
            &[term("x", &scale, u64::MAX, Direction::Higher)],
            &[answer("x", 1, &P2)]
        ),
        Err(Error::Overflow)
    );
    let w = u64::MAX / u64::from(SCALE);
    let terms = [
        term("x", &scale, w, Direction::Higher),
        term("y", &scale, w, Direction::Higher),
    ];
    assert_eq!(
        compose(&terms, &[answer("x", 1, &P2), answer("y", 1, &P2)]),
        Err(Error::Overflow)
    );
    let maximum = compose(&terms[..1], &[answer("x", 1, &P2)]).unwrap();
    assert_eq!(maximum.millionths_floor(), SCALE);
    assert_eq!(maximum.compare(maximum), Ordering::Equal);
    assert!(
        compose(
            &[term("x", &scale, u64::MAX, Direction::Higher)],
            &[answer("x", 0, &P2)]
        )
        .is_ok()
    );
}

#[test]
fn exact_comparison_distinguishes_equal_display_values() {
    let scale = OrderedScore::new(&TWO).unwrap();
    let terms = [
        term("x", &scale, 1, Direction::Higher),
        term("y", &scale, 2_000_000, Direction::Higher),
    ];
    let a = compose(&terms, &[answer("x", 1, &P2), answer("y", 0, &P2)]).unwrap();
    let b = compose(&terms, &[answer("x", 0, &P2), answer("y", 0, &P2)]).unwrap();
    assert_eq!(a.millionths_floor(), b.millionths_floor());
    assert_eq!(a.compare(b), Ordering::Greater);
    assert_eq!(b.compare(a), Ordering::Less);
}

#[test]
fn ranking_ties_reset_and_losers_are_validated_without_executing_values() {
    fn must_not_run() {
        panic!("value executed");
    }
    let scale = OrderedScore::new(&TWO).unwrap();
    let terms = [term("x", &scale, 1, Direction::Higher)];
    let low = [answer("x", 0, &P2)];
    let high = [answer("x", 1, &P2)];
    let bad = [Answer {
        name: "x",
        answer: Err(AnswerError::Backend),
    }];
    let mut candidates = [
        Candidate {
            name: "a",
            answers: &low,
            value: must_not_run as fn(),
        },
        Candidate {
            name: "b",
            answers: &low,
            value: must_not_run as fn(),
        },
        Candidate {
            name: "c",
            answers: &high,
            value: must_not_run as fn(),
        },
    ];
    assert!(matches!(
        rank(&terms, &candidates[..2]),
        Ok(Ranking::Ambiguous { .. })
    ));
    match rank(&terms, &candidates).unwrap() {
        Ranking::Unique { candidate, score } => {
            assert!(std::ptr::eq(candidate, &candidates[2]));
            assert_eq!(score.millionths_floor(), SCALE);
        }
        _ => panic!("expected unique"),
    }
    candidates.reverse();
    assert!(
        matches!(rank(&terms, &candidates), Ok(Ranking::Unique { candidate, .. }) if candidate.name == "c")
    );
    candidates[2].answers = &bad;
    assert!(matches!(
        rank(&terms, &candidates),
        Err(Error::Refused(ScoreFallback::Backend))
    ));
    candidates[2].answers = &low;
    candidates[2].name = "b";
    assert!(matches!(rank(&terms, &candidates), Err(Error::Duplicate)));
    candidates[2].name = "";
    assert!(matches!(rank(&terms, &candidates), Err(Error::Name)));
}

#[test]
fn exact_count_and_utf8_byte_bounds() {
    let scale = OrderedScore::new(&TWO).unwrap();
    let names: Vec<_> = (0..256).map(|i| format!("term-{i}")).collect();
    let terms: Vec<_> = names
        .iter()
        .map(|name| term(name, &scale, 1, Direction::Higher))
        .collect();
    let answers: Vec<_> = names.iter().map(|name| answer(name, 1, &P2)).collect();
    assert_eq!(
        compose(&terms[..255], &answers[..255])
            .unwrap()
            .millionths_floor(),
        SCALE
    );
    assert_eq!(compose(&terms, &answers), Err(Error::Count));
    assert_eq!(compose(&terms[..1], &answers), Err(Error::Count));
    assert_eq!(compose::<()>(&[], &[]), Err(Error::Count));
    let name = "é".repeat(512);
    assert!(
        compose(
            &[term(&name, &scale, 1, Direction::Higher)],
            &[answer(&name, 1, &P2)]
        )
        .is_ok()
    );
    let candidates: Vec<_> = names
        .iter()
        .map(|name| Candidate {
            name,
            answers: &answers[..1],
            value: (),
        })
        .collect();
    assert!(matches!(
        rank(&terms[..1], &candidates[..255]),
        Ok(Ranking::Ambiguous { .. })
    ));
    assert!(matches!(rank(&terms[..1], &candidates), Err(Error::Count)));
    assert!(matches!(
        rank::<(), ()>(&terms[..1], &[]),
        Err(Error::Count)
    ));
}

#[test]
fn largest_ordered_scale_and_byte_exact_term_names() {
    let labels: Vec<_> = (0..255).map(|i| format!("l{i}")).collect();
    let levels: Vec<_> = labels.iter().map(|label| (label.as_str(), ())).collect();
    let distribution: Vec<_> = labels
        .iter()
        .enumerate()
        .map(|(i, label)| (label.as_str(), if i == 254 { SCALE } else { 0 }))
        .collect();
    let scale = OrderedScore::new(&levels).unwrap();
    let terms = [
        term("X", &scale, 1, Direction::Higher),
        term("x", &scale, 1, Direction::Higher),
    ];
    assert_eq!(
        compose(
            &terms,
            &[
                answer("x", 254, &distribution),
                answer("X", 254, &distribution)
            ]
        )
        .unwrap()
        .millionths_floor(),
        SCALE
    );
}
