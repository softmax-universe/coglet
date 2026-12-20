use coglet_guest_rust::decision::{
    AnswerError, ChoiceAnswer, Fallback, MenuError, Probability, Selection,
};
use coglet_guest_rust::noul_screen::*;

fn p(raw: u32) -> Probability {
    Probability::new(raw).unwrap()
}
fn replies<'a>(values: &[(&'a str, u32)]) -> Vec<NoulReply<'a>> {
    values
        .iter()
        .map(|(id, raw)| NoulReply {
            id,
            answer: Ok(*raw),
        })
        .collect()
}

#[test]
fn surface_fixed_vectors_raw_probability_not_certainty() {
    // Pinned surface SDK semantics, without importing a host/surface dependency.
    for (raw, threshold, proceed) in [
        (0, 0, true),
        (0, 1, false),
        (200_000, 800_000, false),
        (499_999, 500_000, false),
        (500_000, 500_000, true),
        (500_000, 500_001, false),
        (799_999, 800_000, false),
        (800_000, 800_000, true),
        (1_000_000, 1_000_000, true),
    ] {
        let want = if proceed {
            Screen::Proceed { p_true: raw }
        } else {
            Screen::Skip { p_true: raw }
        };
        assert_eq!(screen_noul(Ok(raw), p(threshold)), want);
        assert_eq!(want.recommends_call(), proceed);
    }
    for raw in [1_000_001, u32::MAX] {
        assert!(Probability::new(raw).is_err());
        assert_eq!(
            screen_noul(Ok(raw), p(0)),
            Screen::Fallback(AnswerError::Malformed)
        );
    }
    for error in [AnswerError::Backend, AnswerError::Malformed] {
        assert_eq!(screen_noul(Err(error), p(0)), Screen::Fallback(error));
        assert!(!screen_noul(Err(error), p(0)).recommends_call());
    }
}

#[test]
fn all_none_partial_and_no_singleton_authorization() {
    let candidates = [("hold", 0), ("left", 1), ("right", 2)];
    for (values, labels) in [
        ([900_000, 900_000, 900_000], vec!["hold", "left", "right"]),
        ([100_000, 100_000, 100_000], vec![]),
        ([900_000, 100_000, 900_000], vec!["hold", "right"]),
        ([100_000, 900_000, 100_000], vec!["left"]),
    ] {
        let answers = replies(&[
            ("right", values[2]),
            ("hold", values[0]),
            ("left", values[1]),
        ]);
        let menu = screen_menu(&candidates, &answers, p(800_000)).unwrap();
        assert_eq!(menu.labels().collect::<Vec<_>>(), labels);
        if labels.len() < 2 {
            assert_eq!(
                menu.select(Err(AnswerError::Backend), p(0)),
                Selection::Fallback(Fallback::LowConfidence)
            );
        }
    }
}

#[test]
fn choice_uses_only_survivors_and_preserves_existing_policy() {
    let candidates = [("hold", [0, 0]), ("left", [-1, 0]), ("right", [1, 0])];
    let menu = screen_menu(
        &candidates,
        &replies(&[("hold", 900_000), ("left", 0), ("right", 900_000)]),
        p(800_000),
    )
    .unwrap();
    let distribution = [("right", 500_000), ("hold", 500_000)];
    let answer = ChoiceAnswer {
        choice: "right",
        probabilities: &distribution,
        confidence: 800_000,
    };
    assert_eq!(
        menu.select(Ok(answer), p(800_000)),
        Selection::Selected(&candidates[2].1)
    );
    assert_eq!(
        menu.select(Ok(answer), p(800_001)),
        Selection::Fallback(Fallback::LowConfidence)
    );
    // Never invent a different winner for tied probabilities.
    let hold = ChoiceAnswer {
        choice: "hold",
        ..answer
    };
    assert!(
        matches!(menu.select(Ok(hold), p(0)), Selection::Selected(value) if std::ptr::eq(value, &candidates[0].1))
    );
    assert_eq!(
        menu.select(
            Ok(ChoiceAnswer {
                choice: "left",
                ..answer
            }),
            p(0)
        ),
        Selection::Fallback(Fallback::UnofferedChoice)
    );
    for bad in [
        vec![("hold", 500_000), ("left", 500_000)],
        vec![("hold", 500_000), ("hold", 500_000)],
        vec![("hold", 1_000_001), ("right", 0)],
        vec![("hold", 0)],
        vec![("hold", 0), ("right", 0)],
    ] {
        assert_eq!(
            menu.select(
                Ok(ChoiceAnswer {
                    probabilities: &bad,
                    ..answer
                }),
                p(0)
            ),
            Selection::Fallback(Fallback::Malformed)
        );
    }
    assert_eq!(
        menu.select(
            Ok(ChoiceAnswer {
                confidence: 1_000_001,
                ..answer
            }),
            p(0)
        ),
        Selection::Fallback(Fallback::Malformed)
    );
    assert_eq!(
        menu.select(Err(AnswerError::Backend), p(0)),
        Selection::Fallback(Fallback::Backend)
    );
}

#[test]
fn entire_reply_set_validated_atomically_before_failure_or_output() {
    let candidates = [("a", 1), ("b", 2)];
    for bad in [
        vec![],
        replies(&[("a", 1)]),
        replies(&[("a", 1), ("a", 1)]),
        replies(&[("a", 1), ("c", 1)]),
        replies(&[("a", 1_000_001), ("b", 0)]),
    ] {
        assert!(matches!(
            screen_menu(&candidates, &bad, p(0)),
            Err(ScreenError::Malformed)
        ));
    }
    let mut answers = vec![
        NoulReply {
            id: "b",
            answer: Err(AnswerError::Backend),
        },
        NoulReply {
            id: "a",
            answer: Err(AnswerError::Malformed),
        },
    ];
    for _ in 0..2 {
        assert!(matches!(
            screen_menu(&candidates, &answers, p(0)),
            Err(ScreenError::Failed(AnswerError::Malformed))
        ));
        answers.reverse();
    }
    answers[0].answer = Ok(1_000_001);
    assert!(matches!(
        screen_menu(&candidates, &answers, p(0)),
        Err(ScreenError::Malformed)
    ));
    let late_failure = [
        NoulReply {
            id: "a",
            answer: Ok(1_000_000),
        },
        NoulReply {
            id: "b",
            answer: Err(AnswerError::Backend),
        },
    ];
    assert!(matches!(
        screen_menu(&candidates, &late_failure, p(0)),
        Err(ScreenError::Failed(AnswerError::Backend))
    ));
}

#[test]
fn exact_utf8_identities_and_bounds() {
    let candidates = [("é", 1), ("e\u{301}", 2)];
    let menu = screen_menu(
        &candidates,
        &replies(&[("e\u{301}", 1_000_000), ("é", 1_000_000)]),
        p(0),
    )
    .unwrap();
    assert_eq!(menu.labels().collect::<Vec<_>>(), ["é", "e\u{301}"]);
    for bad in [vec![("a", 1), ("a", 2)], vec![("", 1), ("b", 2)]] {
        assert!(matches!(
            screen_menu(&bad, &[], p(0)),
            Err(ScreenError::Menu(_))
        ));
    }
    assert!(matches!(
        screen_menu(&[("a", 1)], &[], p(0)),
        Err(ScreenError::Menu(MenuError::Size))
    ));
    let max = "é".repeat(MAX_ID_BYTES / 2);
    let over = format!("{max}x");
    let boundary = [(max.as_str(), 1), ("b", 2)];
    assert!(screen_menu(&boundary, &replies(&[(max.as_str(), 0), ("b", 0)]), p(0)).is_ok());
    assert!(matches!(
        screen_menu(&[(over.as_str(), 1), ("b", 2)], &[], p(0)),
        Err(ScreenError::Menu(MenuError::Label))
    ));
    for id in ["", over.as_str()] {
        assert!(matches!(
            screen_menu(&boundary, &replies(&[(id, 0), ("b", 0)]), p(0)),
            Err(ScreenError::Bounds)
        ));
    }
    let ids: Vec<_> = (0..=MAX_CANDIDATES).map(|i| format!("id-{i}")).collect();
    let candidates: Vec<_> = ids.iter().map(|id| (id.as_str(), ())).collect();
    let answers: Vec<_> = ids
        .iter()
        .map(|id| NoulReply {
            id,
            answer: Ok(1_000_000),
        })
        .collect();
    let menu = screen_menu(&candidates[..MAX_CANDIDATES], &answers[..MAX_REPLIES], p(0)).unwrap();
    assert_eq!(menu.labels().count(), MAX_OUTPUT_ENTRIES);
    assert!(matches!(
        screen_menu(&candidates, &answers, p(0)),
        Err(ScreenError::Menu(MenuError::Size))
    ));
    assert!(matches!(
        screen_menu(&candidates[..MAX_CANDIDATES], &answers, p(0)),
        Err(ScreenError::Bounds)
    ));
    let too_many = vec![("id-0", 0); MAX_REPLIES + 1];
    assert_eq!(
        menu.select(
            Ok(ChoiceAnswer {
                choice: "id-0",
                probabilities: &too_many,
                confidence: 1_000_000
            }),
            p(0)
        ),
        Selection::Fallback(Fallback::Malformed)
    );
}

#[test]
fn deterministic_offline_replay_never_calls_provider_or_candidates() {
    // No Host/provider argument exists; payload closures panic if executed.
    fn sentinel() {
        panic!("candidate executed");
    }
    let candidates: [(&str, fn()); 2] = [("a", sentinel), ("b", sentinel)];
    let recorded = replies(&[("b", 900_000), ("a", 900_000)]);
    let distribution = [("b", 500_000), ("a", 500_000)];
    for _ in 0..100 {
        let menu = screen_menu(&candidates, &recorded, p(800_000)).unwrap();
        assert_eq!(menu.labels().collect::<Vec<_>>(), ["a", "b"]);
        let got = menu.select(
            Ok(ChoiceAnswer {
                choice: "b",
                probabilities: &distribution,
                confidence: 900_000,
            }),
            p(800_000),
        );
        assert!(matches!(got, Selection::Selected(value) if std::ptr::eq(value, &candidates[1].1)));
    }
}
