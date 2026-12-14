use std::cell::Cell;

use coglet_surface_rust::decision::{
    AnswerError, InvalidProbability, Probability, Route, route_noul,
};
use coglet_surface_rust::noul_screen::{Screen, screen_noul};

fn p(raw: u32) -> Probability {
    Probability::new(raw).unwrap()
}

#[test]
fn integer_millionths_zero_half_and_one() {
    for raw in [0, 500_000, 1_000_000] {
        assert_eq!(p(raw).millionths(), raw);
        assert_eq!(
            screen_noul(Ok(raw), p(raw)),
            Screen::Proceed { p_true: raw }
        );
    }
    assert_eq!(screen_noul(Ok(0), p(1)), Screen::Skip { p_true: 0 });
    assert_eq!(
        screen_noul(Ok(500_000), p(500_001)),
        Screen::Skip { p_true: 500_000 }
    );
    assert_eq!(
        screen_noul(Ok(999_999), p(1_000_000)),
        Screen::Skip { p_true: 999_999 }
    );
    assert_eq!(
        screen_noul(Ok(1_000_000), p(0)),
        Screen::Proceed { p_true: 1_000_000 }
    );
}

#[test]
fn equality_inclusive_and_just_below_threshold() {
    let threshold = p(800_000);
    assert_eq!(
        screen_noul(Ok(799_999), threshold),
        Screen::Skip { p_true: 799_999 }
    );
    assert_eq!(
        screen_noul(Ok(800_000), threshold),
        Screen::Proceed { p_true: 800_000 }
    );
    assert_eq!(
        screen_noul(Ok(800_001), threshold),
        Screen::Proceed { p_true: 800_001 }
    );
}

#[test]
fn invalid_probability_and_threshold_refused_without_clamping() {
    for raw in [1_000_001, u32::MAX] {
        assert_eq!(Probability::new(raw), Err(InvalidProbability));
        assert_eq!(
            screen_noul(Ok(raw), p(0)),
            Screen::Fallback(AnswerError::Malformed)
        );
    }
    assert_eq!(screen_noul(Ok(0), p(0)), Screen::Proceed { p_true: 0 });
    assert_eq!(
        screen_noul(Ok(1_000_000), p(1_000_000)),
        Screen::Proceed { p_true: 1_000_000 }
    );
}

#[test]
fn backend_and_malformed_refusal_never_proceeds() {
    let threshold = p(0);
    assert_eq!(
        screen_noul(Err(AnswerError::Malformed), threshold),
        Screen::Fallback(AnswerError::Malformed)
    );
    assert_eq!(
        screen_noul(Err(AnswerError::Backend), threshold),
        Screen::Fallback(AnswerError::Backend)
    );
    assert!(!screen_noul(Err(AnswerError::Malformed), threshold).recommends_call());
    assert!(!screen_noul(Err(AnswerError::Backend), threshold).recommends_call());
    // A valid answer still proceeds at threshold 0; refusals are answer-owned.
    assert!(screen_noul(Ok(0), threshold).recommends_call());
}

#[test]
fn raw_p_true_skips_confident_false_instead_of_certainty_routing() {
    let threshold = p(800_000);
    for raw in [0, 1, 100_000, 200_000] {
        let screened = screen_noul(Ok(raw), threshold);
        assert_eq!(screened, Screen::Skip { p_true: raw });
        assert!(!screened.recommends_call());
        // High P(false) is Ready(false) under certainty routing; the screen skips.
        assert_eq!(route_noul(Ok(raw), threshold), Route::Ready(false));
    }
    // max(200_000, 800_000) meets an 800_000 certainty bar; raw P(true) does not.
    assert_eq!(
        screen_noul(Ok(200_000), threshold),
        Screen::Skip { p_true: 200_000 }
    );
    assert_eq!(
        screen_noul(Ok(499_999), threshold),
        Screen::Skip { p_true: 499_999 }
    );
    // 500_000 is a routing tie, not a silent screen approval.
    assert_eq!(
        screen_noul(Ok(500_000), threshold),
        Screen::Skip { p_true: 500_000 }
    );
    assert!(!screen_noul(Ok(500_000), threshold).recommends_call());
}

#[test]
fn deterministic_replayed_value_output() {
    let threshold = p(800_000);
    let cases = [
        (Ok(0), Screen::Skip { p_true: 0 }),
        (Ok(499_999), Screen::Skip { p_true: 499_999 }),
        (Ok(500_000), Screen::Skip { p_true: 500_000 }),
        (Ok(799_999), Screen::Skip { p_true: 799_999 }),
        (Ok(800_000), Screen::Proceed { p_true: 800_000 }),
        (Ok(1_000_000), Screen::Proceed { p_true: 1_000_000 }),
        (Ok(1_000_001), Screen::Fallback(AnswerError::Malformed)),
        (
            Err(AnswerError::Malformed),
            Screen::Fallback(AnswerError::Malformed),
        ),
        (
            Err(AnswerError::Backend),
            Screen::Fallback(AnswerError::Backend),
        ),
    ];
    for _replay in 0..100 {
        for (input, want) in cases {
            let got = screen_noul(input, threshold);
            assert_eq!(got, want);
            if let Screen::Proceed { p_true } | Screen::Skip { p_true } = got {
                assert_eq!(p_true, input.unwrap());
            }
        }
    }
}

#[test]
fn no_effect_sentinel_and_no_authority() {
    let effects = Cell::new(0);
    let sentinel = || {
        effects.set(effects.get() + 1);
        panic!("screen must not execute caller effects");
    };
    let proceed = screen_noul(Ok(900_000), p(800_000));
    let skip = screen_noul(Ok(100_000), p(800_000));
    let fallback = screen_noul(Err(AnswerError::Backend), p(0));
    assert_eq!(proceed, Screen::Proceed { p_true: 900_000 });
    assert_eq!(skip, Screen::Skip { p_true: 100_000 });
    assert_eq!(fallback, Screen::Fallback(AnswerError::Backend));
    assert!(proceed.recommends_call());
    assert!(!skip.recommends_call());
    assert!(!fallback.recommends_call());
    assert_eq!(effects.get(), 0);
    // Proceed still requires independent caller authority before any effect.
    let application_authorized = false;
    if proceed.recommends_call() && application_authorized {
        sentinel();
    }
    if skip.recommends_call() || fallback.recommends_call() {
        sentinel();
    }
    assert_eq!(effects.get(), 0);
    let _ = sentinel;
}
