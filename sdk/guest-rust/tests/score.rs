use coglet_guest_rust::decision::{AnswerError, Probability, SCALE};
use coglet_guest_rust::score::{
    OrderedScore, ScoreAnswer, ScoreError, ScoreFallback, ScoreRoute, ScoreSelection,
};

fn p(value: u32) -> Probability {
    Probability::new(value).unwrap()
}

fn route<'a, T>(
    offered: &OrderedScore<'a, T>,
    ordinal: usize,
    probabilities: &[(&str, u32)],
    confidence: u32,
    threshold: u32,
) -> ScoreRoute<'a, T> {
    offered.select(
        Ok(ScoreAnswer {
            ordinal,
            probabilities,
            confidence,
        }),
        p(threshold),
    )
}

#[test]
fn level_sizes_1_2_255_256() {
    for size in [0, 1, 2, 255, 256] {
        let labels: Vec<_> = (0..size).map(|n| format!("level-{n}")).collect();
        let entries: Vec<_> = labels.iter().map(|s| (s.as_str(), ())).collect();
        let result = OrderedScore::new(&entries);
        if (2..=255).contains(&size) {
            assert_eq!(result.unwrap().labels().count(), size);
        } else {
            assert_eq!(result.unwrap_err(), ScoreError::Size);
        }
    }
}

#[test]
fn empty_duplicate_and_overlong_labels_rejected() {
    assert_eq!(
        OrderedScore::new(&[("", 1), ("b", 2)]).unwrap_err(),
        ScoreError::Label
    );
    assert_eq!(
        OrderedScore::new(&[("a", 1), ("a", 2)]).unwrap_err(),
        ScoreError::DuplicateLabel
    );
    let label = "é".repeat(512);
    assert!(OrderedScore::new(&[(&label, 1), ("b", 2)]).is_ok());
    let label = "é".repeat(513);
    assert_eq!(
        OrderedScore::new(&[(&label, 1), ("b", 2)]).unwrap_err(),
        ScoreError::Label
    );
    let label = "a".repeat(1024);
    assert!(OrderedScore::new(&[(&label, 1), ("b", 2)]).is_ok());
    let label = "a".repeat(1025);
    assert_eq!(
        OrderedScore::new(&[(&label, 1), ("b", 2)]).unwrap_err(),
        ScoreError::Label
    );
    let crab = "🦀".repeat(256);
    assert!(OrderedScore::new(&[(&crab, 1), ("b", 2)]).is_ok());
    let crab = "🦀".repeat(257);
    assert_eq!(
        OrderedScore::new(&[(&crab, 1), ("b", 2)]).unwrap_err(),
        ScoreError::Label
    );
}

#[test]
fn caller_order_is_zero_based_ordinal_not_lexical_or_argmax() {
    #[derive(Debug, PartialEq, Eq)]
    struct Candidate(u8);
    let entries = [
        ("z-low", Candidate(7)),
        ("a-high", Candidate(8)),
        ("middle", Candidate(9)),
    ];
    let offered = OrderedScore::new(&entries).unwrap();
    assert_eq!(
        offered.labels().collect::<Vec<_>>(),
        ["z-low", "a-high", "middle"]
    );
    let distribution = [("a-high", 0), ("middle", SCALE), ("z-low", 0)];
    for (ordinal, expected) in [(0, &entries[0].1), (1, &entries[1].1), (2, &entries[2].1)] {
        let ScoreRoute::Selected(selected) =
            route(&offered, ordinal, &distribution, 900_000, 800_000)
        else {
            panic!()
        };
        assert_eq!(selected.ordinal, ordinal as u8);
        assert!(std::ptr::eq(selected.value, expected));
        assert_eq!(
            selected,
            ScoreSelection {
                ordinal: ordinal as u8,
                value: expected
            }
        );
    }
}

#[test]
fn last_valid_ordinal_selects_and_out_of_range_is_malformed() {
    let labels: Vec<_> = (0..255).map(|n| format!("level-{n}")).collect();
    let entries: Vec<_> = labels
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i))
        .collect();
    let offered = OrderedScore::new(&entries).unwrap();
    let distribution: Vec<_> = labels
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), if i == 254 { SCALE } else { 0 }))
        .collect();
    let ScoreRoute::Selected(selected) = route(&offered, 254, &distribution, 0, 0) else {
        panic!()
    };
    assert_eq!(selected.ordinal, 254);
    assert!(std::ptr::eq(selected.value, &entries[254].1));
    for ordinal in [255, 256, usize::MAX] {
        assert_eq!(
            route(&offered, ordinal, &distribution, 0, 0),
            ScoreRoute::Fallback(ScoreFallback::Malformed)
        );
    }
}

#[test]
fn integer_bounds_and_threshold_minus_equal_plus() {
    assert_eq!(p(0).millionths(), 0);
    assert_eq!(p(SCALE).millionths(), SCALE);
    assert!(Probability::new(SCALE + 1).is_err());
    assert!(Probability::new(u32::MAX).is_err());
    let entries = [("low", 1), ("high", 2)];
    let offered = OrderedScore::new(&entries).unwrap();
    let distribution = [("low", 0), ("high", SCALE)];
    for threshold in [1, 800_000, SCALE - 1] {
        for confidence in [threshold - 1, threshold, threshold + 1] {
            let result = route(&offered, 1, &distribution, confidence, threshold);
            assert_eq!(
                result,
                if confidence < threshold {
                    ScoreRoute::Fallback(ScoreFallback::LowConfidence)
                } else {
                    ScoreRoute::Selected(ScoreSelection {
                        ordinal: 1,
                        value: &entries[1].1,
                    })
                }
            );
        }
    }
    for value in [0, SCALE] {
        assert!(matches!(
            route(&offered, 1, &distribution, value, value),
            ScoreRoute::Selected(_)
        ));
    }
}

#[test]
fn missing_duplicate_unknown_keys_and_bad_totals_are_malformed() {
    let entries = [("low", 1), ("high", 2)];
    let offered = OrderedScore::new(&entries).unwrap();
    for distribution in [
        vec![],
        vec![("low", SCALE)],
        vec![("low", 0), ("high", 0)],
        vec![("low", SCALE), ("low", 0)],
        vec![("low", SCALE), ("other", 0)],
        vec![("low", 999_999), ("high", 0)],
        vec![("low", SCALE), ("high", 1)],
        vec![("low", u32::MAX), ("high", 0)],
        vec![("low", SCALE), ("high", 0), ("extra", 0)],
        vec![("", SCALE), ("high", 0)],
        vec![("LOW", SCALE), ("high", 0)],
        vec![("low ", SCALE), ("high", 0)],
        vec![("low\0", SCALE), ("high", 0)],
    ] {
        // Low confidence or a valid ordinal cannot hide a malformed distribution.
        assert_eq!(
            route(&offered, 0, &distribution, 0, 900_000),
            ScoreRoute::Fallback(ScoreFallback::Malformed),
            "{distribution:?}"
        );
    }
    let huge = vec![("low", 0); 100_000];
    assert_eq!(
        route(&offered, 0, &huge, 0, 0),
        ScoreRoute::Fallback(ScoreFallback::Malformed)
    );
}

#[test]
fn bad_confidence_and_backend_errors_are_explicit() {
    let entries = [("low", 1), ("high", 2)];
    let offered = OrderedScore::new(&entries).unwrap();
    let distribution = [("low", SCALE), ("high", 0)];
    for error in [AnswerError::Malformed, AnswerError::Backend] {
        assert_eq!(
            offered.select(Err(error), p(0)),
            ScoreRoute::Fallback(error.into())
        );
    }
    for invalid in [SCALE + 1, u32::MAX] {
        assert_eq!(
            route(&offered, 0, &distribution, invalid, 0),
            ScoreRoute::Fallback(ScoreFallback::Malformed)
        );
    }
    assert_eq!(
        route(&offered, 0, &distribution, 799_999, 800_000),
        ScoreRoute::Fallback(ScoreFallback::LowConfidence)
    );
}

#[test]
fn unicode_labels_are_byte_exact() {
    let composed = "\u{e9}";
    let decomposed = "e\u{301}";
    assert_ne!(composed, decomposed);
    let entries = [(composed, 0), (decomposed, 1)];
    let offered = OrderedScore::new(&entries).unwrap();
    let distribution = [(decomposed, 700_000), (composed, 300_000)];
    let ScoreRoute::Selected(selected) = route(&offered, 1, &distribution, SCALE, 0) else {
        panic!()
    };
    assert_eq!(selected.ordinal, 1);
    assert!(std::ptr::eq(selected.value, &entries[1].1));
    let wrong_levels = [(composed, 0), ("other", 1)];
    let wrong = OrderedScore::new(&wrong_levels).unwrap();
    let wrong_distribution = [(decomposed, SCALE), ("other", 0)];
    assert_eq!(
        route(&wrong, 0, &wrong_distribution, SCALE, 0),
        ScoreRoute::Fallback(ScoreFallback::Malformed)
    );
}

#[test]
fn selection_never_invokes_native_callbacks_or_actions() {
    use std::cell::Cell;
    let invoked = Cell::new(false);
    let action = || invoked.set(true);
    let entries: [(&str, &dyn Fn()); 2] = [("low", &action), ("high", &action)];
    let offered = OrderedScore::new(&entries).unwrap();
    let distribution = [("low", 0), ("high", SCALE)];
    assert!(matches!(
        route(&offered, 1, &distribution, SCALE, SCALE),
        ScoreRoute::Selected(_)
    ));
    assert!(matches!(
        offered.select(Err(AnswerError::Backend), p(0)),
        ScoreRoute::Fallback(_)
    ));
    assert!(matches!(
        route(&offered, 9, &distribution, SCALE, 0),
        ScoreRoute::Fallback(ScoreFallback::Malformed)
    ));
    assert!(!invoked.get());
    let ScoreRoute::Selected(selected) = route(&offered, 1, &distribution, SCALE, 0) else {
        panic!()
    };
    (selected.value)();
    assert!(invoked.get());
}
