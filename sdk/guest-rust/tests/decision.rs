use coglet_guest_rust::decision::{
    AnswerError, ChoiceAnswer, Fallback, LegalMenu, MenuError, NoulSelection, Probability, SCALE,
    Selection, route_noul,
};

fn p(value: u32) -> Probability {
    Probability::new(value).unwrap()
}

#[test]
fn menu_sizes_1_2_255_256() {
    for size in [0, 1, 2, 255, 256] {
        let labels: Vec<_> = (0..size).map(|n| format!("label-{n}")).collect();
        let entries: Vec<_> = labels.iter().map(|s| (s.as_str(), ())).collect();
        let result = LegalMenu::new(&entries);
        if (2..=255).contains(&size) {
            assert_eq!(result.unwrap().labels().count(), size);
        } else {
            assert_eq!(result.unwrap_err(), MenuError::Size);
        }
    }
}

#[test]
fn empty_duplicate_and_overlong_labels_rejected() {
    assert_eq!(
        LegalMenu::new(&[("", 1), ("b", 2)]).unwrap_err(),
        MenuError::Label
    );
    assert_eq!(
        LegalMenu::new(&[("a", 1), ("a", 2)]).unwrap_err(),
        MenuError::DuplicateLabel
    );
    let label = "é".repeat(512);
    assert!(LegalMenu::new(&[(&label, 1), ("b", 2)]).is_ok());
    let label = "é".repeat(513);
    assert_eq!(
        LegalMenu::new(&[(&label, 1), ("b", 2)]).unwrap_err(),
        MenuError::Label
    );
}

#[test]
fn valid_choice_is_exact_caller_owned_candidate() {
    // Not Clone: selection cannot reconstruct a candidate from backend content.
    #[derive(Debug)]
    struct Candidate(Vec<u8>);
    let entries = [
        ("wait", Candidate(vec![1])),
        ("move", Candidate(vec![2, 3])),
    ];
    let menu = LegalMenu::new(&entries).unwrap();
    assert_eq!(menu.labels().collect::<Vec<_>>(), ["wait", "move"]);
    let distribution = [("move", 900_000), ("wait", 100_000)];
    let answer = ChoiceAnswer {
        choice: "move",
        probabilities: &distribution,
        confidence: 900_000,
    };
    for _ in 0..2 {
        let Selection::Selected(selected) = menu.select(Ok(answer), p(800_000)) else {
            panic!()
        };
        assert!(std::ptr::eq(selected, &entries[1].1));
        assert_eq!(selected.0, [2, 3]);
    }
}

#[test]
fn integer_bounds_and_threshold_minus_equal_plus() {
    assert_eq!(p(0).millionths(), 0);
    assert_eq!(p(SCALE).millionths(), SCALE);
    assert!(Probability::new(SCALE + 1).is_err());
    assert!(Probability::new(u32::MAX).is_err());
    let entries = [("a", 1), ("b", 2)];
    let menu = LegalMenu::new(&entries).unwrap();
    for threshold in [1, 800_000, SCALE - 1] {
        for confidence in [threshold - 1, threshold, threshold + 1] {
            let result = menu.select(
                Ok(ChoiceAnswer {
                    choice: "b",
                    probabilities: &[("a", 0), ("b", SCALE)],
                    confidence,
                }),
                p(threshold),
            );
            assert_eq!(
                result,
                if confidence < threshold {
                    Selection::Fallback(Fallback::LowConfidence)
                } else {
                    Selection::Selected(&entries[1].1)
                }
            );
        }
    }
    for value in [0, SCALE] {
        assert!(matches!(
            menu.select(
                Ok(ChoiceAnswer {
                    choice: "a",
                    probabilities: &[("a", SCALE), ("b", 0)],
                    confidence: value
                }),
                p(value)
            ),
            Selection::Selected(_)
        ));
    }
}

#[test]
fn unoffered_malformed_backend_and_low_confidence_only_fallback() {
    let entries = [("a", 1), ("b", 2)];
    let menu = LegalMenu::new(&entries).unwrap();
    let distribution = [("a", SCALE), ("b", 0)];
    assert_eq!(
        menu.select(
            Ok(ChoiceAnswer {
                choice: "c",
                probabilities: &distribution,
                confidence: SCALE
            }),
            p(0)
        ),
        Selection::Fallback(Fallback::UnofferedChoice)
    );
    for error in [AnswerError::Malformed, AnswerError::Backend] {
        assert_eq!(
            menu.select(Err(error), p(0)),
            Selection::Fallback(error.into())
        );
    }
    for invalid in [SCALE + 1, u32::MAX] {
        assert_eq!(
            menu.select(
                Ok(ChoiceAnswer {
                    choice: "a",
                    probabilities: &distribution,
                    confidence: invalid
                }),
                p(0)
            ),
            Selection::Fallback(Fallback::Malformed)
        );
    }
    for distribution in [
        vec![],
        vec![("a", SCALE)],
        vec![("a", 0), ("b", 0)],
        vec![("a", SCALE), ("a", 0)],
        vec![("a", SCALE), ("c", 0)],
        vec![("a", SCALE), ("b", 1)],
        vec![("a", u32::MAX), ("b", 0)],
        vec![("a", SCALE), ("b", 0), ("c", 0)],
    ] {
        assert_eq!(
            menu.select(
                Ok(ChoiceAnswer {
                    choice: "a",
                    probabilities: &distribution,
                    confidence: SCALE
                }),
                p(0)
            ),
            Selection::Fallback(Fallback::Malformed)
        );
    }
    assert_eq!(
        menu.select(
            Ok(ChoiceAnswer {
                choice: "a",
                probabilities: &distribution,
                confidence: 799_999
            }),
            p(800_000)
        ),
        Selection::Fallback(Fallback::LowConfidence)
    );
}

#[test]
fn confident_false_noul_is_not_approval() {
    assert_eq!(
        route_noul(Ok(0), p(900_000)),
        NoulSelection::Confident(false)
    );
    assert_eq!(
        route_noul(Ok(SCALE), p(900_000)),
        NoulSelection::Confident(true)
    );
    for true_probability in [100_001, 100_000, 99_999, 899_999, 900_000, 900_001] {
        let confidence = true_probability.max(SCALE - true_probability);
        assert_eq!(
            route_noul(Ok(true_probability), p(900_000)),
            if confidence < 900_000 {
                NoulSelection::Fallback(Fallback::LowConfidence)
            } else {
                NoulSelection::Confident(true_probability > SCALE / 2)
            }
        );
    }
    // Intentional stricter guest tie policy, not parity with host Routing::Act.
    for threshold in [0, 499_999, 500_000, 500_001, SCALE] {
        assert_eq!(
            route_noul(Ok(500_000), p(threshold)),
            NoulSelection::Fallback(Fallback::LowConfidence)
        );
    }
    assert_eq!(
        route_noul(Ok(SCALE + 1), p(0)),
        NoulSelection::Fallback(Fallback::Malformed)
    );
    for error in [AnswerError::Malformed, AnswerError::Backend] {
        assert_eq!(
            route_noul(Err(error), p(0)),
            NoulSelection::Fallback(error.into())
        );
    }
}

#[test]
fn selection_never_invokes_native_callbacks_or_actions() {
    use std::cell::Cell;
    let invoked = Cell::new(false);
    let action = || invoked.set(true);
    let entries: [(&str, &dyn Fn()); 2] = [("a", &action), ("b", &action)];
    let menu = LegalMenu::new(&entries).unwrap();
    assert!(matches!(
        menu.select(
            Ok(ChoiceAnswer {
                choice: "a",
                probabilities: &[("a", SCALE), ("b", 0)],
                confidence: SCALE
            }),
            p(SCALE)
        ),
        Selection::Selected(_)
    ));
    assert!(matches!(
        menu.select(Err(AnswerError::Backend), p(0)),
        Selection::Fallback(_)
    ));
    assert!(!invoked.get());
}
