use coglet_surface_rust::decision::{
    AnswerError, ChoiceAnswer, Escalation, LegalMenu, MenuError, Probability, Route, route_noul,
};

fn p(raw: u32) -> Probability {
    Probability::new(raw).unwrap()
}

/// Valid distribution over `labels`: all mass on the first, none elsewhere.
fn dist<'a>(labels: &[&'a str]) -> Vec<(&'a str, u32)> {
    labels
        .iter()
        .enumerate()
        .map(|(n, label)| (*label, if n == 0 { 1_000_000 } else { 0 }))
        .collect()
}

fn answer<'a>(
    choice: &'a str,
    confidence: u32,
    probabilities: &'a [(&'a str, u32)],
) -> Result<ChoiceAnswer<'a>, AnswerError> {
    Ok(ChoiceAnswer {
        choice,
        confidence,
        probabilities,
    })
}

#[test]
fn menu_sizes_1_2_255_256() {
    for size in [0, 1, 2, 255, 256] {
        let labels: Vec<_> = (0..size).map(|n| format!("option-{n}")).collect();
        let candidates: Vec<_> = labels
            .iter()
            .enumerate()
            .map(|(n, s)| (s.as_str(), n))
            .collect();
        let names: Vec<&str> = labels.iter().map(String::as_str).collect();
        let d = dist(&names);
        match LegalMenu::new(&candidates) {
            Ok(menu) => {
                assert!([2, 255].contains(&size));
                assert_eq!(
                    menu.select(answer(labels.last().unwrap(), 1_000_000, &d), p(0)),
                    Route::Ready(&(size - 1))
                );
            }
            Err(error) => {
                assert!([0, 1, 256].contains(&size));
                assert_eq!(error, MenuError::Size);
            }
        }
    }
}

#[test]
fn empty_duplicate_and_oversize_labels_rejected() {
    assert_eq!(
        LegalMenu::new(&[("", 0), ("b", 1)]).unwrap_err(),
        MenuError::Label
    );
    assert_eq!(
        LegalMenu::new(&[("a", 0), ("a", 1)]).unwrap_err(),
        MenuError::DuplicateLabel
    );
    let boundary = "é".repeat(512); // UTF-8 bytes, not character count
    let too_long = format!("{boundary}x");
    assert!(LegalMenu::new(&[(boundary.as_str(), 0), ("b", 1)]).is_ok());
    assert_eq!(
        LegalMenu::new(&[(too_long.as_str(), 0), ("b", 1)]).unwrap_err(),
        MenuError::Label
    );
}

#[test]
fn valid_choice_returns_exact_caller_owned_nonclone_candidate() {
    struct Candidate {
        private_state: Box<u8>,
    }
    let candidates = [
        (
            "a",
            Candidate {
                private_state: Box::new(7),
            },
        ),
        (
            "b",
            Candidate {
                private_state: Box::new(9),
            },
        ),
    ];
    let menu = LegalMenu::new(&candidates).unwrap();
    let d = dist(&["a", "b"]);
    for (label, candidate) in &candidates {
        match menu.select(answer(label, 900_000, &d), p(800_000)) {
            Route::Ready(selected) => {
                assert!(std::ptr::eq(selected, candidate));
                assert!(std::ptr::eq(
                    selected.private_state.as_ref(),
                    candidate.private_state.as_ref()
                ));
            }
            Route::Escalate(reason) => panic!("unexpected escalation: {reason:?}"),
        }
    }
}

#[test]
fn unoffered_malformed_backend_and_low_confidence_only_escalate() {
    let candidates = [("a", 10), ("b", 20)];
    let menu = LegalMenu::new(&candidates).unwrap();
    let d = dist(&["a", "b"]);
    for (input, reason) in [
        (answer("c", 1_000_000, &d), Escalation::UnofferedChoice),
        (answer("A", 1_000_000, &d), Escalation::UnofferedChoice),
        (answer("a ", 1_000_000, &d), Escalation::UnofferedChoice),
        (answer("", 1_000_000, &d), Escalation::UnofferedChoice),
        (answer("a", 1_000_001, &d), Escalation::Malformed),
        (answer("a", u32::MAX, &d), Escalation::Malformed),
        (Err(AnswerError::Malformed), Escalation::Malformed),
        (Err(AnswerError::Backend), Escalation::Backend),
        (answer("b", 799_999, &d), Escalation::LowConfidence),
    ] {
        assert_eq!(menu.select(input, p(800_000)), Route::Escalate(reason));
    }
}

#[test]
fn integer_millionths_bounds_and_threshold_minus_equal_plus() {
    for raw in [0, 1, 999_999, 1_000_000] {
        assert_eq!(p(raw).millionths(), raw);
    }
    for raw in [1_000_001, u32::MAX] {
        assert!(Probability::new(raw).is_err()); // invalid confidence/threshold
    }
    let candidates = [("a", 10), ("b", 20)];
    let menu = LegalMenu::new(&candidates).unwrap();
    let d = dist(&["a", "b"]);
    for raw in [799_999, 800_000, 800_001] {
        assert_eq!(
            menu.select(answer("a", raw, &d), p(800_000)),
            if raw < 800_000 {
                Route::Escalate(Escalation::LowConfidence)
            } else {
                Route::Ready(&candidates[0].1)
            }
        );
    }
    assert_eq!(menu.select(answer("a", 0, &d), p(0)), Route::Ready(&10));
    assert_eq!(
        menu.select(answer("a", 999_999, &d), p(1_000_000)),
        Route::Escalate(Escalation::LowConfidence)
    );
    assert_eq!(
        menu.select(answer("a", 1_000_000, &d), p(1_000_000)),
        Route::Ready(&10)
    );
}

#[test]
fn confident_false_noul_is_not_approval() {
    for raw in [0, 100_000, 200_000] {
        assert_eq!(route_noul(Ok(raw), p(800_000)), Route::Ready(false));
    }
    for raw in [799_999, 800_000, 800_001] {
        assert_eq!(
            route_noul(Ok(raw), p(800_000)),
            if raw < 800_000 {
                Route::Escalate(Escalation::LowConfidence)
            } else {
                Route::Ready(true)
            }
        );
        assert_eq!(
            route_noul(Ok(1_000_000 - raw), p(800_000)),
            if raw < 800_000 {
                Route::Escalate(Escalation::LowConfidence)
            } else {
                Route::Ready(false)
            }
        );
    }
    assert_eq!(
        route_noul(Ok(500_000), p(800_000)),
        Route::Escalate(Escalation::LowConfidence)
    );
    assert_eq!(route_noul(Ok(1_000_000), p(1_000_000)), Route::Ready(true));
    assert_eq!(route_noul(Ok(0), p(1_000_000)), Route::Ready(false));
    for raw in [1_000_001, u32::MAX] {
        assert_eq!(
            route_noul(Ok(raw), p(0)),
            Route::Escalate(Escalation::Malformed)
        );
    }
    assert_eq!(
        route_noul(Err(AnswerError::Malformed), p(0)),
        Route::Escalate(Escalation::Malformed)
    );
    assert_eq!(
        route_noul(Err(AnswerError::Backend), p(0)),
        Route::Escalate(Escalation::Backend)
    );
}

#[test]
fn selection_never_invokes_native_callbacks_or_actions() {
    use std::cell::Cell;
    let calls = Cell::new(0);
    // Even executable values are returned by reference, never invoked.
    let action: Box<dyn Fn()> = Box::new(|| calls.set(calls.get() + 1));
    let other: Box<dyn Fn()> = Box::new(|| panic!("must not execute"));
    let candidates = [("a", action), ("b", other)];
    let menu = LegalMenu::new(&candidates).unwrap();
    let d = dist(&["a", "b"]);
    assert!(matches!(
        menu.select(answer("a", 1_000_000, &d), p(800_000)),
        Route::Ready(_)
    ));
    assert!(matches!(
        menu.select(answer("b", 1_000_000, &d), p(800_000)),
        Route::Ready(_)
    ));
    assert!(matches!(
        menu.select(Err(AnswerError::Backend), p(800_000)),
        Route::Escalate(_)
    ));
    assert_eq!(calls.get(), 0);
}

#[test]
fn malformed_full_distribution_never_ready() {
    let candidates = [("a", 10), ("b", 20), ("c", 30)];
    let menu = LegalMenu::new(&candidates).unwrap();
    let valid: [(&str, u32); 3] = [("c", 100_000), ("a", 300_000), ("b", 600_000)];
    // Valid in any order, chosen label need not be the argmax.
    assert_eq!(
        menu.select(answer("c", 900_000, &valid), p(0)),
        Route::Ready(&30)
    );
    let bad: Vec<(&str, Vec<(&str, u32)>)> = vec![
        ("empty", vec![]),
        ("missing label", vec![("a", 500_000), ("b", 500_000)]),
        (
            "missing label same length",
            vec![("a", 500_000), ("b", 250_000), ("b", 250_000)],
        ),
        (
            "duplicate label",
            vec![("a", 500_000), ("a", 500_000), ("b", 0), ("c", 0)],
        ),
        (
            "extra label",
            vec![("a", 500_000), ("b", 250_000), ("c", 250_000), ("d", 0)],
        ),
        (
            "unoffered replaces offered",
            vec![("a", 500_000), ("b", 250_000), ("z", 250_000)],
        ),
        (
            "case differs",
            vec![("a", 500_000), ("b", 250_000), ("C", 250_000)],
        ),
        (
            "sum short",
            vec![("a", 500_000), ("b", 250_000), ("c", 249_999)],
        ),
        (
            "sum over",
            vec![("a", 500_000), ("b", 250_000), ("c", 250_001)],
        ),
        ("sum zero", vec![("a", 0), ("b", 0), ("c", 0)]),
        (
            "entry above scale",
            vec![("a", 1_000_001), ("b", 0), ("c", 0)],
        ),
        ("u32 overflow", vec![("a", u32::MAX), ("b", 2), ("c", 0)]),
        (
            "wraps u32 to scale",
            vec![("a", u32::MAX), ("b", 1_000_001), ("c", 0)],
        ),
        (
            "all max",
            vec![("a", u32::MAX), ("b", u32::MAX), ("c", u32::MAX)],
        ),
    ];
    for (name, distribution) in &bad {
        for threshold in [0, 800_000, 1_000_000] {
            for choice in ["a", "c"] {
                assert_eq!(
                    menu.select(answer(choice, 1_000_000, distribution), p(threshold)),
                    Route::Escalate(Escalation::Malformed),
                    "{name} / {choice} / {threshold}"
                );
            }
        }
    }
    // Malformed distribution beats low confidence; unoffered choice is still named.
    let short = [("a", 500_000), ("b", 250_000), ("c", 249_999)];
    assert_eq!(
        menu.select(answer("a", 0, &short), p(1_000_000)),
        Route::Escalate(Escalation::Malformed)
    );
    assert_eq!(
        menu.select(answer("z", 1_000_000, &short), p(0)),
        Route::Escalate(Escalation::UnofferedChoice)
    );
}

#[test]
fn distribution_is_checked_against_menu_in_two_label_extremes() {
    let candidates = [("a", 1), ("b", 2)];
    let menu = LegalMenu::new(&candidates).unwrap();
    for split in [0, 1, 500_000, 999_999, 1_000_000] {
        let d = [("b", 1_000_000 - split), ("a", split)];
        assert_eq!(
            menu.select(answer("a", 1_000_000, &d), p(1_000_000)),
            Route::Ready(&1)
        );
    }
    // A distribution for a different (even same-sized) menu is refused.
    let other = [("x", 500_000), ("y", 500_000)];
    assert_eq!(
        menu.select(answer("a", 1_000_000, &other), p(0)),
        Route::Escalate(Escalation::Malformed)
    );
    // Failures from the caller still win over distribution checks.
    assert_eq!(
        menu.select(Err(AnswerError::Backend), p(0)),
        Route::Escalate(Escalation::Backend)
    );
    assert_eq!(
        menu.select(Err(AnswerError::Malformed), p(0)),
        Route::Escalate(Escalation::Malformed)
    );
}

#[test]
fn noul_exact_tie_always_refuses_at_every_threshold() {
    for threshold in [0, 1, 499_999, 500_000, 500_001, 800_000, 999_999, 1_000_000] {
        assert_eq!(
            route_noul(Ok(500_000), p(threshold)),
            Route::Escalate(Escalation::LowConfidence),
            "threshold {threshold}"
        );
    }
    // One unit off the tie is classified once the threshold admits it.
    assert_eq!(route_noul(Ok(500_001), p(500_001)), Route::Ready(true));
    assert_eq!(route_noul(Ok(499_999), p(500_001)), Route::Ready(false));
    assert_eq!(route_noul(Ok(500_001), p(0)), Route::Ready(true));
    assert_eq!(route_noul(Ok(499_999), p(0)), Route::Ready(false));
    assert_eq!(
        route_noul(Ok(500_001), p(500_002)),
        Route::Escalate(Escalation::LowConfidence)
    );
    assert_eq!(
        route_noul(Ok(499_999), p(500_002)),
        Route::Escalate(Escalation::LowConfidence)
    );
    // Backend failure is reported as such, not as a tie.
    assert_eq!(
        route_noul(Err(AnswerError::Backend), p(0)),
        Route::Escalate(Escalation::Backend)
    );
}
