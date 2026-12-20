use coglet_surface_rust::{
    box_decision::{BoxAnswer, BoxQuestion, Coordinates, QuestionError},
    decision::{AnswerError, Escalation, Probability, Route},
};

fn threshold(raw: u32) -> Probability {
    Probability::new(raw).unwrap()
}

fn question() -> BoxQuestion {
    BoxQuestion::new(640, 480, Coordinates::TopLeftHalfOpenPixels).unwrap()
}

#[test]
fn equality_routes_the_exact_caller_owned_answer_without_mutation() {
    let answer = BoxAnswer {
        edges: [10, 20, 110, 80],
        confidence: 800_000,
    };
    let original = answer;
    for _ in 0..2 {
        match question().select(Ok(&answer), threshold(800_000)) {
            Route::Ready(selected) => assert!(std::ptr::eq(selected, &answer)),
            other => panic!("unexpected route: {other:?}"),
        }
    }
    assert_eq!(answer, original);
    assert_eq!(
        question().select(Ok(&answer), threshold(800_001)),
        Route::Escalate(Escalation::LowConfidence)
    );
    assert_eq!(
        question().select(Ok(&answer), threshold(799_999)),
        Route::Ready(&answer)
    );
}

#[test]
fn half_open_edge_bounds_and_single_pixel_regions_select() {
    for edges in [[0, 0, 640, 480], [639, 479, 640, 480], [0, 0, 1, 1]] {
        let answer = BoxAnswer {
            edges,
            confidence: 1_000_000,
        };
        assert_eq!(
            question().select(Ok(&answer), threshold(1_000_000)),
            Route::Ready(&answer)
        );
    }
    let max = i64::from(u32::MAX);
    let huge = BoxQuestion::new(max, max, Coordinates::TopLeftHalfOpenPixels).unwrap();
    let answer = BoxAnswer {
        edges: [0, 0, max, max],
        confidence: 0,
    };
    assert_eq!(
        huge.select(Ok(&answer), threshold(0)),
        Route::Ready(&answer)
    );
}

#[test]
fn empty_inverted_negative_and_out_of_bounds_geometry_refuses_before_confidence() {
    for edges in [
        [0, 0, 0, 1],
        [0, 0, 1, 0],
        [1, 1, 1, 1],
        [20, 0, 10, 1],
        [0, 20, 1, 10],
        [-1, 0, 1, 1],
        [0, -1, 1, 1],
        [0, 0, 641, 480],
        [0, 0, 640, 481],
        [640, 0, 641, 1],
        [0, 0, i64::MAX, i64::MAX],
        [i64::MIN, i64::MIN, 1, 1],
        [i64::MAX, i64::MAX, i64::MIN, i64::MIN],
    ] {
        let answer = BoxAnswer {
            edges,
            confidence: 0,
        };
        assert_eq!(
            question().select(Ok(&answer), threshold(1_000_000)),
            Route::Escalate(Escalation::Malformed),
            "{edges:?}"
        );
        assert_eq!(
            question().select(Ok(&answer), threshold(0)),
            Route::Escalate(Escalation::Malformed),
            "{edges:?}"
        );
    }
}

#[test]
fn invalid_dimensions_and_ambiguous_conventions_reject() {
    for (width, height) in [
        (0, 1),
        (1, 0),
        (-1, 1),
        (1, -1),
        (i64::MAX, 1),
        (1, i64::MAX),
        (i64::from(u32::MAX) + 1, 1),
    ] {
        assert_eq!(
            BoxQuestion::new(width, height, Coordinates::TopLeftHalfOpenPixels),
            Err(QuestionError::Dimensions)
        );
    }
    assert_eq!(
        BoxQuestion::new(640, 480, Coordinates::Unsupported),
        Err(QuestionError::Coordinates)
    );
}

#[test]
fn malformed_backend_and_low_confidence_remain_explicit_fallbacks() {
    for raw in [0, 1_000_000] {
        for (input, reason) in [
            (AnswerError::Malformed, Escalation::Malformed),
            (AnswerError::Backend, Escalation::Backend),
        ] {
            assert_eq!(
                question().select(Err(input), threshold(raw)),
                Route::Escalate(reason)
            );
        }
    }
    let answer = BoxAnswer {
        edges: [0, 0, 1, 1],
        confidence: 0,
    };
    assert_eq!(
        question().select(Ok(&answer), threshold(1)),
        Route::Escalate(Escalation::LowConfidence)
    );
    assert_eq!(
        question().select(Ok(&answer), threshold(0)),
        Route::Ready(&answer)
    );
}

#[test]
fn raw_confidence_and_thresholds_are_checked_not_clamped() {
    for raw in [1_000_001, u32::MAX] {
        assert!(Probability::new(raw).is_err());
        let answer = BoxAnswer {
            edges: [0, 0, 1, 1],
            confidence: raw,
        };
        assert_eq!(
            question().select(Ok(&answer), threshold(0)),
            Route::Escalate(Escalation::Malformed)
        );
    }
    assert!(Probability::new(0).is_ok());
    assert!(Probability::new(1_000_000).is_ok());
}
