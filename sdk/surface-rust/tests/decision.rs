use coglet_surface_rust::decision::{
    AnswerError, ChoiceAnswer, Escalation, LegalMenu, MenuError, Probability, Route, route_noul,
};

fn p(raw: u32) -> Probability {
    Probability::new(raw).unwrap()
}

fn answer(choice: &str, confidence: u32) -> Result<ChoiceAnswer<'_>, AnswerError> {
    Ok(ChoiceAnswer { choice, confidence })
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
        match LegalMenu::new(&candidates) {
            Ok(menu) => {
                assert!([2, 255].contains(&size));
                assert_eq!(
                    menu.select(answer(labels.last().unwrap(), 1_000_000), p(0)),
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
    for (label, candidate) in &candidates {
        match menu.select(answer(label, 900_000), p(800_000)) {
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
    for (input, reason) in [
        (answer("c", 1_000_000), Escalation::UnofferedChoice),
        (answer("A", 1_000_000), Escalation::UnofferedChoice),
        (answer("a ", 1_000_000), Escalation::UnofferedChoice),
        (answer("", 1_000_000), Escalation::UnofferedChoice),
        (answer("a", 1_000_001), Escalation::Malformed),
        (answer("a", u32::MAX), Escalation::Malformed),
        (Err(AnswerError::Malformed), Escalation::Malformed),
        (Err(AnswerError::Backend), Escalation::Backend),
        (answer("b", 799_999), Escalation::LowConfidence),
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
    for raw in [799_999, 800_000, 800_001] {
        assert_eq!(
            menu.select(answer("a", raw), p(800_000)),
            if raw < 800_000 {
                Route::Escalate(Escalation::LowConfidence)
            } else {
                Route::Ready(&candidates[0].1)
            }
        );
    }
    assert_eq!(menu.select(answer("a", 0), p(0)), Route::Ready(&10));
    assert_eq!(
        menu.select(answer("a", 999_999), p(1_000_000)),
        Route::Escalate(Escalation::LowConfidence)
    );
    assert_eq!(
        menu.select(answer("a", 1_000_000), p(1_000_000)),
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
    assert_eq!(route_noul(Ok(500_000), p(500_000)), Route::Ready(true));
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
    assert!(matches!(
        menu.select(answer("a", 1_000_000), p(800_000)),
        Route::Ready(_)
    ));
    assert!(matches!(
        menu.select(answer("b", 1_000_000), p(800_000)),
        Route::Ready(_)
    ));
    assert!(matches!(
        menu.select(Err(AnswerError::Backend), p(800_000)),
        Route::Escalate(_)
    ));
    assert_eq!(calls.get(), 0);
}
