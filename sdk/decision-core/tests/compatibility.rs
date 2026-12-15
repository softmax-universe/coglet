use coglet_decision_core::{guest, surface};

#[test]
fn public_profiles_retain_distinct_type_identity() {
    use std::any::TypeId;
    assert_ne!(
        TypeId::of::<guest::decision::Probability>(),
        TypeId::of::<surface::decision::Probability>()
    );
    assert_ne!(
        TypeId::of::<guest::decision::InvalidProbability>(),
        TypeId::of::<surface::decision::InvalidProbability>()
    );
    assert_ne!(
        TypeId::of::<guest::decision::MenuError>(),
        TypeId::of::<surface::decision::MenuError>()
    );
    assert_ne!(
        TypeId::of::<guest::decision::AnswerError>(),
        TypeId::of::<surface::decision::AnswerError>()
    );
    assert_ne!(
        TypeId::of::<guest::composite_score::Score>(),
        TypeId::of::<guest::weighted_score::Score>()
    );
    assert_eq!(
        surface::decision::Probability::new(1_000_000)
            .unwrap()
            .millionths(),
        1_000_000
    );
    assert!(surface::decision::Probability::new(1_000_001).is_err());
}

#[test]
fn choice_compound_errors_retain_profile_precedence() {
    let entries = [("a", 1), ("b", 2)];
    let guest = guest::decision::LegalMenu::new(&entries).unwrap();
    let surface = surface::decision::LegalMenu::new(&entries).unwrap();
    let zero = guest::decision::Probability::new(0).unwrap();
    assert_eq!(
        guest.select(
            Ok(guest::decision::ChoiceAnswer {
                choice: "unoffered",
                confidence: 0,
                probabilities: &[],
            }),
            zero
        ),
        guest::decision::Selection::Fallback(guest::decision::Fallback::Malformed)
    );
    assert_eq!(
        surface.select(
            Ok(surface::decision::ChoiceAnswer {
                choice: "unoffered",
                confidence: 0,
                probabilities: &[],
            }),
            surface::decision::Probability::new(0).unwrap()
        ),
        surface::decision::Route::Escalate(surface::decision::Escalation::UnofferedChoice)
    );
}

#[test]
fn noul_thresholds_and_ties_match_both_profiles() {
    for raw in [
        0,
        1,
        499_999,
        500_000,
        500_001,
        999_999,
        1_000_000,
        1_000_001,
        u32::MAX,
    ] {
        for threshold in [0, 499_999, 500_000, 500_001, 999_999, 1_000_000] {
            let threshold = guest::decision::Probability::new(threshold).unwrap();
            let left = guest::decision::route_noul(Ok(raw), threshold);
            let right = surface::decision::route_noul(
                Ok(raw),
                surface::decision::Probability::new(threshold.millionths()).unwrap(),
            );
            match (left, right) {
                (
                    guest::decision::NoulSelection::Confident(a),
                    surface::decision::Route::Ready(b),
                ) => assert_eq!(a, b),
                (
                    guest::decision::NoulSelection::Fallback(guest::decision::Fallback::Malformed),
                    surface::decision::Route::Escalate(surface::decision::Escalation::Malformed),
                ) => (),
                (
                    guest::decision::NoulSelection::Fallback(
                        guest::decision::Fallback::LowConfidence,
                    ),
                    surface::decision::Route::Escalate(
                        surface::decision::Escalation::LowConfidence,
                    ),
                ) => (),
                pair => panic!("profile mismatch: {pair:?}"),
            }
        }
    }
}

#[test]
fn box_profiles_keep_signed_and_binding_policies() {
    use guest::r#box as g;
    use surface::box_decision as s;
    let threshold = guest::decision::Probability::new(0).unwrap();
    let image = g::Image::new(u32::MAX as u64, u32::MAX as u64).unwrap();
    let edges = [0, 0, u32::MAX as u64, u32::MAX as u64];
    let binding = g::Binding {
        request_id: Some("expected"),
        question_id: None,
    };
    let answer = g::BoxAnswer {
        edges,
        confidence: 0,
        binding,
    };
    let g::Selection::Selected(rect) = g::route_box(
        image,
        g::CoordinateConvention::TopLeftHalfOpenPixels,
        binding,
        Ok(Some(answer)),
        threshold,
    ) else {
        panic!("valid max geometry");
    };
    assert_eq!(rect.area(), u64::from(u32::MAX) * u64::from(u32::MAX));
    assert_eq!(
        g::route_box(
            image,
            g::CoordinateConvention::TopLeftHalfOpenPixels,
            g::Binding {
                request_id: Some("wrong"),
                question_id: None
            },
            Ok(Some(answer)),
            threshold
        ),
        g::Selection::Escalate(g::Refusal::Binding)
    );
    let question = s::BoxQuestion::new(
        i64::from(u32::MAX),
        i64::from(u32::MAX),
        s::Coordinates::TopLeftHalfOpenPixels,
    )
    .unwrap();
    let answer = s::BoxAnswer {
        edges: [-1, 0, 1, 1],
        confidence: 0,
    };
    assert_eq!(
        question.select(
            Ok(&answer),
            surface::decision::Probability::new(threshold.millionths()).unwrap()
        ),
        surface::decision::Route::Escalate(surface::decision::Escalation::Malformed)
    );
}
