use coglet_guest_rust::{
    r#box::{
        Binding, BoxAnswer, CoordinateConvention, Image, MAX_DIMENSION, Refusal, Selection,
        route_box,
    },
    decision::{AnswerError, Probability, SCALE},
};

const PIXELS: CoordinateConvention = CoordinateConvention::TopLeftHalfOpenPixels;
const BINDING: Binding<'static> = Binding {
    request_id: Some("request"),
    question_id: Some("target"),
};

fn answer(edges: [u64; 4], confidence: u32) -> BoxAnswer<'static> {
    BoxAnswer {
        edges,
        confidence,
        binding: BINDING,
    }
}

fn route(value: BoxAnswer<'_>, threshold: u32) -> Selection {
    route_box(
        Image::new(640, 480).unwrap(),
        PIXELS,
        BINDING,
        Ok(Some(value)),
        Probability::new(threshold).unwrap(),
    )
}

#[test]
fn dimensions_and_probability_bounds() {
    for (w, h) in [
        (0, 1),
        (1, 0),
        (0, 0),
        (MAX_DIMENSION + 1, 1),
        (1, MAX_DIMENSION + 1),
        (u64::MAX, u64::MAX),
    ] {
        assert_eq!(Image::new(w, h), Err(Refusal::Dimensions));
    }
    for (w, h) in [(1, 1), (640, 480), (MAX_DIMENSION, MAX_DIMENSION)] {
        assert!(Image::new(w, h).is_ok());
    }
    assert!(Probability::new(0).is_ok());
    assert!(Probability::new(SCALE).is_ok());
    assert!(Probability::new(SCALE + 1).is_err());
    assert!(Probability::new(u32::MAX).is_err());
}

#[test]
fn geometry_table_never_clamps_or_accepts_empty_edges() {
    for edges in [
        [0, 0, 0, 1],
        [0, 0, 1, 0],
        [10, 0, 9, 1],
        [0, 10, 1, 9],
        [0, 0, 641, 480],
        [0, 0, 640, 481],
        [640, 0, 641, 1],
        [0, 480, 1, 481],
        [u64::MAX, 0, 1, 1],
        [0, 0, u64::MAX, u64::MAX],
    ] {
        assert_eq!(
            route(answer(edges, SCALE), 0),
            Selection::Escalate(Refusal::Geometry),
            "{edges:?}"
        );
    }
    for edges in [
        [0, 0, 640, 480],
        [639, 479, 640, 480],
        [0, 0, 1, 1],
        [12, 14, 20, 30],
    ] {
        let Selection::Selected(rect) = route(answer(edges, SCALE), SCALE) else {
            panic!("{edges:?}")
        };
        assert_eq!(rect.edges().map(u64::from), edges);
        assert_eq!(rect.area(), (edges[2] - edges[0]) * (edges[3] - edges[1]));
    }
}

#[test]
fn confidence_threshold_equality_and_validation_before_routing() {
    for (confidence, threshold, selected) in [
        (0, 0, true),
        (0, 1, false),
        (SCALE, SCALE, true),
        (799_999, 800_000, false),
        (800_000, 800_000, true),
        (800_001, 800_000, true),
    ] {
        let outcome = route(answer([0, 0, 1, 1], confidence), threshold);
        assert_eq!(matches!(outcome, Selection::Selected(_)), selected);
        if !selected {
            assert_eq!(outcome, Selection::Escalate(Refusal::LowConfidence));
        }
    }
    for confidence in [SCALE + 1, u32::MAX] {
        assert_eq!(
            route(answer([0, 0, 1, 1], confidence), 0),
            Selection::Escalate(Refusal::Malformed)
        );
    }
    // Low confidence cannot hide malformed geometry.
    assert_eq!(
        route(answer([0, 0, 0, 0], 0), SCALE),
        Selection::Escalate(Refusal::Geometry)
    );
}

#[test]
fn missing_malformed_backend_and_unsupported_units() {
    let image = Image::new(1, 1).unwrap();
    let threshold = Probability::new(0).unwrap();
    for (input, expected) in [
        (Ok(None), Refusal::Missing),
        (Err(AnswerError::Malformed), Refusal::Malformed),
        (Err(AnswerError::Backend), Refusal::Backend),
    ] {
        assert_eq!(
            route_box(image, PIXELS, BINDING, input, threshold),
            Selection::Escalate(expected)
        );
    }
    assert_eq!(
        route_box(
            image,
            CoordinateConvention::Unsupported,
            BINDING,
            Ok(Some(answer([0, 0, 1, 1], SCALE))),
            threshold
        ),
        Selection::Escalate(Refusal::CoordinateConvention)
    );
}

#[test]
fn bindings_are_byte_exact_and_require_supplied_expectations() {
    for binding in [
        Binding {
            request_id: None,
            ..BINDING
        },
        Binding {
            question_id: None,
            ..BINDING
        },
        Binding {
            request_id: Some("REQUEST"),
            ..BINDING
        },
        Binding {
            question_id: Some("target "),
            ..BINDING
        },
        Binding {
            question_id: Some("other"),
            ..BINDING
        },
    ] {
        assert_eq!(
            route(
                BoxAnswer {
                    binding,
                    ..answer([0, 0, 1, 1], SCALE)
                },
                0
            ),
            Selection::Escalate(Refusal::Binding)
        );
    }
    let long = "x".repeat(1025);
    for id in ["", &long] {
        let binding = Binding {
            request_id: Some(id),
            ..BINDING
        };
        assert_eq!(
            route_box(
                Image::new(1, 1).unwrap(),
                PIXELS,
                binding,
                Ok(Some(BoxAnswer {
                    binding,
                    ..answer([0, 0, 1, 1], SCALE)
                })),
                Probability::new(0).unwrap()
            ),
            Selection::Escalate(Refusal::Binding)
        );
    }
    let bound = "x".repeat(1024);
    let binding = Binding {
        request_id: Some(&bound),
        ..BINDING
    };
    assert!(matches!(
        route_box(
            Image::new(1, 1).unwrap(),
            PIXELS,
            binding,
            Ok(Some(BoxAnswer {
                binding,
                ..answer([0, 0, 1, 1], SCALE)
            })),
            Probability::new(0).unwrap()
        ),
        Selection::Selected(_)
    ));
    // Bindings may be checked externally; None deliberately makes no claim.
    assert!(matches!(
        route_box(
            Image::new(1, 1).unwrap(),
            PIXELS,
            Binding::default(),
            Ok(Some(BoxAnswer {
                binding: Binding::default(),
                ..answer([0, 0, 1, 1], SCALE)
            })),
            Probability::new(0).unwrap()
        ),
        Selection::Selected(_)
    ));
}

#[test]
fn maximal_image_area_is_exact_without_overflow() {
    let Selection::Selected(rect) = route_box(
        Image::new(MAX_DIMENSION, MAX_DIMENSION).unwrap(),
        PIXELS,
        BINDING,
        Ok(Some(answer([0, 0, MAX_DIMENSION, MAX_DIMENSION], SCALE))),
        Probability::new(SCALE).unwrap(),
    ) else {
        panic!()
    };
    assert_eq!(rect.area(), 18_446_744_065_119_617_025);
}

#[test]
fn exhaustive_small_geometry_property_and_immutable_deterministic_inputs() {
    // Exhaust all valid/invalid orderings and one-past boundaries for small images.
    for width in 1..=4 {
        for height in 1..=4 {
            let image = Image::new(width, height).unwrap();
            for left in 0..=width + 1 {
                for right in 0..=width + 1 {
                    for top in 0..=height + 1 {
                        for bottom in 0..=height + 1 {
                            let value = answer([left, top, right, bottom], 700_000);
                            let before = value;
                            let run = || {
                                route_box(
                                    image,
                                    PIXELS,
                                    BINDING,
                                    Ok(Some(value)),
                                    Probability::new(700_000).unwrap(),
                                )
                            };
                            let first = run();
                            assert_eq!(first, run());
                            assert_eq!(value, before);
                            let valid =
                                left < right && top < bottom && right <= width && bottom <= height;
                            assert_eq!(matches!(first, Selection::Selected(_)), valid);
                            if let Selection::Selected(rect) = first {
                                assert_eq!(rect.edges().map(u64::from), value.edges);
                                assert!(rect.area() > 0);
                            }
                        }
                    }
                }
            }
        }
    }
}
