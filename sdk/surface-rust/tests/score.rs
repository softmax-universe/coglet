use coglet_surface_rust::decision::{AnswerError, Escalation, MenuError, Probability, Route};
use coglet_surface_rust::score::{Score, ScoreAnswer, ScoreSelection};

fn threshold(value: u32) -> Probability {
    Probability::new(value).unwrap()
}

fn route<'a>(
    score: &Score<'a>,
    selected: &str,
    distribution: &[(&str, u32)],
    confidence: u32,
    minimum: u32,
) -> Route<ScoreSelection<'a>> {
    score.select(
        Ok(ScoreAnswer {
            selected,
            distribution,
            confidence,
        }),
        threshold(minimum),
    )
}

#[test]
fn level_count_boundaries_and_last_ordinal() {
    for count in [0, 1, 256, 1024] {
        let labels: Vec<String> = (0..count).map(|i| format!("level-{i}")).collect();
        let levels: Vec<&str> = labels.iter().map(String::as_str).collect();
        assert_eq!(Score::new(&levels).unwrap_err(), MenuError::Size);
    }
    for count in [2, 255] {
        let labels: Vec<String> = (0..count).map(|i| format!("level-{i}")).collect();
        let levels: Vec<&str> = labels.iter().map(String::as_str).collect();
        let score = Score::new(&levels).unwrap();
        let distribution: Vec<(&str, u32)> = levels
            .iter()
            .enumerate()
            .map(|(i, label)| (*label, if i == 0 { 1_000_000 } else { 0 }))
            .collect();
        assert_eq!(
            route(
                &score,
                levels[count - 1],
                &distribution,
                1_000_000,
                1_000_000
            ),
            Route::Ready(ScoreSelection {
                label: levels[count - 1],
                ordinal: (count - 1) as u8
            })
        );
    }
}

#[test]
fn exact_utf8_byte_limits_and_duplicates() {
    for label in ["x".repeat(1024), "é".repeat(512), "🦀".repeat(256)] {
        assert!(Score::new(&[label.as_str(), "other"]).is_ok());
    }
    for label in [
        String::new(),
        "x".repeat(1025),
        "é".repeat(513),
        "🦀".repeat(257),
    ] {
        assert_eq!(
            Score::new(&[label.as_str(), "other"]).unwrap_err(),
            MenuError::Label
        );
    }
    for label in ["low", "高", "🦀"] {
        assert_eq!(
            Score::new(&[label, "other", label]).unwrap_err(),
            MenuError::DuplicateLabel
        );
    }
    // Visually similar labels are distinct bytes; neither trimming nor NFC occurs.
    assert!(Score::new(&["é", "e\u{301}", " low", "low", " "]).is_ok());
}

#[test]
fn order_is_caller_order_not_lexical_distribution_order_or_argmax() {
    let levels = ["高", "middle", "a"];
    let score = Score::new(&levels).unwrap();
    let distribution = [("a", 0), ("middle", 1_000_000), ("高", 0)];
    for (ordinal, label) in levels.iter().enumerate() {
        assert_eq!(
            route(&score, label, &distribution, 800_000, 800_000),
            Route::Ready(ScoreSelection {
                label,
                ordinal: ordinal as u8
            })
        );
    }
    assert!(std::ptr::eq(score.levels(), &levels));
}

#[test]
fn complete_distribution_is_required_including_zero_mass_levels() {
    let score = Score::new(&["low", "high"]).unwrap();
    let bad: &[&[(&str, u32)]] = &[
        &[],
        &[("low", 1_000_000)],
        &[("low", 1_000_000), ("high", 0), ("extra", 0)],
        &[("low", 500_000), ("low", 500_000)],
        &[("low", 1_000_000), ("extra", 0)],
        &[("", 1_000_000), ("high", 0)],
        &[("low", 999_999), ("high", 0)],
        &[("low", 1_000_000), ("high", 1)],
        &[("low", 0), ("high", 0)],
        &[("low", 1_000_001), ("high", 0)],
        &[("low", u32::MAX), ("high", 1)],
        &[("low", 1_000_000), ("high", u32::MAX)],
    ];
    for distribution in bad {
        // Even low confidence/unknown selection cannot hide malformed mass.
        for (selected, confidence) in [("low", 1_000_000), ("unknown", 0)] {
            assert_eq!(
                route(&score, selected, distribution, confidence, 900_000),
                Route::Escalate(Escalation::Malformed),
                "{distribution:?}"
            );
        }
    }
    let huge = vec![("low", 0); 100_000];
    assert_eq!(
        route(&score, "low", &huge, 0, 0),
        Route::Escalate(Escalation::Malformed)
    );
}

#[test]
fn confidence_boundaries_and_unknown_selection_are_explicit() {
    let score = Score::new(&["low", "high"]).unwrap();
    let distribution = [("low", 200_000), ("high", 800_000)];
    for (confidence, minimum, expected) in [
        (
            0,
            0,
            Route::Ready(ScoreSelection {
                label: "high",
                ordinal: 1,
            }),
        ),
        (
            800_000,
            800_000,
            Route::Ready(ScoreSelection {
                label: "high",
                ordinal: 1,
            }),
        ),
        (
            1_000_000,
            1_000_000,
            Route::Ready(ScoreSelection {
                label: "high",
                ordinal: 1,
            }),
        ),
        (799_999, 800_000, Route::Escalate(Escalation::LowConfidence)),
        (0, 1, Route::Escalate(Escalation::LowConfidence)),
        (1_000_001, 0, Route::Escalate(Escalation::Malformed)),
        (u32::MAX, 0, Route::Escalate(Escalation::Malformed)),
    ] {
        assert_eq!(
            route(&score, "high", &distribution, confidence, minimum),
            expected
        );
    }
    for selected in ["missing", "", "High"] {
        assert_eq!(
            route(&score, selected, &distribution, 0, 1_000_000),
            Route::Escalate(Escalation::UnofferedChoice)
        );
    }
    assert!(Probability::new(1_000_001).is_err());
    assert!(Probability::new(u32::MAX).is_err());
}

#[test]
fn malformed_late_entries_and_long_answer_labels_never_select() {
    let score = Score::new(&["low", "mid", "high"]).unwrap();
    let long = "x".repeat(1025);
    for distribution in [
        [("low", 1_000_000), ("mid", 0), ("mid", 0)],
        [("low", 1_000_000), ("mid", 0), ("other", 0)],
        [("low", 1_000_000), ("mid", 0), (long.as_str(), 0)],
    ] {
        assert_eq!(
            route(&score, "low", &distribution, 1_000_000, 0),
            Route::Escalate(Escalation::Malformed)
        );
    }
    let valid = [("low", 1_000_000), ("mid", 0), ("high", 0)];
    assert_eq!(
        route(&score, &long, &valid, 1_000_000, 0),
        Route::Escalate(Escalation::Malformed)
    );
}

#[test]
fn backend_and_decode_failures_are_not_fallbacks() {
    let score = Score::new(&["low", "high"]).unwrap();
    for (error, expected) in [
        (AnswerError::Backend, Escalation::Backend),
        (AnswerError::Malformed, Escalation::Malformed),
    ] {
        assert_eq!(
            score.select(Err(error), threshold(0)),
            Route::Escalate(expected)
        );
    }
}

#[test]
fn inputs_are_unchanged_and_replay_is_deterministic() {
    let levels = ["bad", "okay", "good"];
    let distribution = [("good", 700_000), ("bad", 100_000), ("okay", 200_000)];
    let original_levels = levels;
    let original_distribution = distribution;
    let answer = ScoreAnswer {
        selected: "okay",
        distribution: &distribution,
        confidence: 750_000,
    };
    let original_answer = answer;
    let score = Score::new(&levels).unwrap();
    for _ in 0..1000 {
        assert_eq!(
            score.select(Ok(answer), threshold(750_000)),
            Route::Ready(ScoreSelection {
                label: "okay",
                ordinal: 1
            })
        );
        assert_eq!(
            score.select(Ok(answer), threshold(750_001)),
            Route::Escalate(Escalation::LowConfidence)
        );
    }
    assert_eq!(levels, original_levels);
    assert_eq!(distribution, original_distribution);
    assert_eq!(answer, original_answer);
}
