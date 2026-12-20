use coglet_surface_rust::composite_score::{
    CompositeError as E, MAX_TERMS, MAX_WEIGHT, composite_score,
};
use coglet_surface_rust::decision::AnswerError;

#[test]
fn weighted_recorded_values_and_exact_endpoints() {
    let weights = [("a", 3), ("b", 1)];
    assert_eq!(
        composite_score(&weights, &[("b", Ok(1_000_000)), ("a", Ok(800_000))])
            .unwrap()
            .millionths(),
        850_000
    );
    for p in [0, 1, 500_000, 999_999, 1_000_000] {
        assert_eq!(
            composite_score(&weights, &[("a", Ok(p)), ("b", Ok(p))])
                .unwrap()
                .millionths(),
            p
        );
    }
}

#[test]
fn all_independent_permutations_are_identical() {
    let weights = [("a", 1), ("b", 7), ("c", 3)];
    let recorded = [("a", Ok(1)), ("b", Ok(999_999)), ("c", Ok(500_000))];
    let orders = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    let expected = composite_score(&weights, &recorded).unwrap();
    assert_eq!(expected.millionths(), 772_727);
    for w in orders {
        for r in orders {
            assert_eq!(
                composite_score(&w.map(|i| weights[i]), &r.map(|i| recorded[i])),
                Ok(expected)
            );
        }
    }
}

#[test]
fn rounding_is_once_nearest_with_exact_halves_up() {
    // Numerators one below, exactly at, and one above an even-denominator tie.
    for (weight, expected) in [(49, 0), (50, 1), (51, 1)] {
        assert_eq!(
            composite_score(
                &[("a", weight), ("b", 100 - weight)],
                &[("a", Ok(1)), ("b", Ok(0))]
            )
            .unwrap()
            .millionths(),
            expected
        );
    }
    for (weight, expected) in [(49, 999_999), (50, 1_000_000), (51, 1_000_000)] {
        assert_eq!(
            composite_score(
                &[("a", weight), ("b", 100 - weight)],
                &[("a", Ok(1_000_000)), ("b", Ok(999_999))]
            )
            .unwrap()
            .millionths(),
            expected
        );
    }
    // Odd denominator: 1/3 rounds down; 2/3 rounds up.
    for (a, expected) in [(1, 0), (2, 1)] {
        assert_eq!(
            composite_score(&[("a", a), ("b", 3 - a)], &[("a", Ok(1)), ("b", Ok(0))])
                .unwrap()
                .millionths(),
            expected
        );
    }
    assert_eq!(
        composite_score(
            &[("a", 1), ("b", 1), ("c", 1)],
            &[("a", Ok(1)), ("b", Ok(1)), ("c", Ok(0))]
        )
        .unwrap()
        .millionths(),
        1
    );
}

#[test]
fn maximum_bounds_require_wide_intermediates_and_remain_exact() {
    let names: Vec<_> = (0..MAX_TERMS).map(|i| format!("q{i}")).collect();
    let weights: Vec<_> = names.iter().map(|n| (n.as_str(), MAX_WEIGHT)).collect();
    let mut recorded: Vec<_> = names.iter().map(|n| (n.as_str(), Ok(1_000_000))).collect();
    assert!(MAX_TERMS as u128 * u128::from(MAX_WEIGHT) * 1_000_000 > u128::from(u64::MAX));
    assert_eq!(
        composite_score(&weights, &recorded).unwrap().millionths(),
        1_000_000
    );
    recorded[0].1 = Ok(0);
    assert_eq!(
        composite_score(&weights, &recorded).unwrap().millionths(),
        996_078
    );
    // Ratios, not magnitude, determine the mean.
    assert_eq!(
        composite_score(
            &[("a", MAX_WEIGHT), ("b", MAX_WEIGHT)],
            &[("a", Ok(1)), ("b", Ok(0))]
        )
        .unwrap()
        .millionths(),
        1
    );
    assert_eq!(
        composite_score(
            &[("a", MAX_WEIGHT), ("b", 1)],
            &[("a", Ok(1_000_000)), ("b", Ok(0))]
        )
        .unwrap()
        .millionths(),
        1_000_000
    );
}

#[test]
fn zero_out_of_range_weights_and_term_limits_are_rejected() {
    assert_eq!(composite_score(&[], &[]), Err(E::ZeroTotalWeight));
    for weight in [0, MAX_WEIGHT + 1, u64::MAX] {
        assert_eq!(
            composite_score(&[("a", weight)], &[("a", Ok(0))]),
            Err(E::Weight)
        );
    }
    let names: Vec<_> = (0..=MAX_TERMS).map(|i| format!("q{i}")).collect();
    let weights: Vec<_> = names.iter().map(|n| (n.as_str(), 1)).collect();
    let recorded: Vec<_> = names.iter().map(|n| (n.as_str(), Ok(0))).collect();
    assert_eq!(composite_score(&weights, &recorded), Err(E::TermCount));
    assert_eq!(composite_score(&weights[..1], &recorded), Err(E::TermCount));
    assert_eq!(composite_score(&weights, &recorded[..1]), Err(E::TermCount));
}

#[test]
fn coverage_is_complete_named_unique_and_not_positional() {
    let weights = [("a", 1), ("b", 1)];
    for recorded in [
        vec![],
        vec![("a", Ok(1))],
        vec![("a", Ok(1)), ("c", Ok(1))],
        vec![("a", Ok(1)), ("b", Ok(1)), ("c", Ok(1))],
    ] {
        assert_eq!(composite_score(&weights, &recorded), Err(E::Coverage));
    }
    assert_eq!(composite_score(&[], &[("a", Ok(1))]), Err(E::Coverage));
    assert_eq!(
        composite_score(&weights, &[("a", Ok(1)), ("a", Ok(1))]),
        Err(E::DuplicateName)
    );
    assert_eq!(
        composite_score(&[("a", 1), ("a", 2)], &[("a", Ok(1)), ("b", Ok(1))]),
        Err(E::DuplicateName)
    );
    assert_eq!(
        composite_score(&[("A", 1)], &[("a", Ok(1))]),
        Err(E::Coverage)
    );
    assert_eq!(
        composite_score(&[("é", 1)], &[("e\u{301}", Ok(1))]),
        Err(E::Coverage)
    );
}

#[test]
fn name_limits_are_utf8_bytes_and_not_character_counts() {
    let max = "é".repeat(512);
    assert_eq!(
        composite_score(&[(&max, 1)], &[(&max, Ok(123))])
            .unwrap()
            .millionths(),
        123
    );
    let over = format!("{max}x");
    for bad in ["", &over] {
        assert_eq!(composite_score(&[(bad, 1)], &[("a", Ok(0))]), Err(E::Name));
        assert_eq!(composite_score(&[("a", 1)], &[(bad, Ok(0))]), Err(E::Name));
    }
}

#[test]
fn malformed_or_failed_answers_never_yield_a_partial_score() {
    for raw in [1_000_001, u32::MAX] {
        assert_eq!(
            composite_score(&[("a", 1)], &[("a", Ok(raw))]),
            Err(E::Malformed)
        );
    }
    for (failure, expected) in [
        (AnswerError::Malformed, E::Malformed),
        (AnswerError::Backend, E::Backend),
    ] {
        assert_eq!(
            composite_score(
                &[("a", MAX_WEIGHT), ("b", 1)],
                &[("a", Ok(1_000_000)), ("b", Err(failure))]
            ),
            Err(expected)
        );
    }
}

#[test]
fn small_integer_domain_matches_independent_rational_reference() {
    for a in 1u64..=15 {
        for b in 1u64..=15 {
            for p in 0..=12u32 {
                let total = a + b;
                let sum = a * u64::from(p) + b * u64::from(12 - p);
                let quotient = sum / total;
                let remainder = sum % total;
                let expected = quotient + u64::from(remainder * 2 >= total);
                assert_eq!(
                    u64::from(
                        composite_score(&[("a", a), ("b", b)], &[("b", Ok(12 - p)), ("a", Ok(p))])
                            .unwrap()
                            .millionths()
                    ),
                    expected
                );
            }
        }
    }
}
