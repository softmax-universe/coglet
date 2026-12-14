use coglet_guest_rust::composite_score::*;
use std::cmp::Ordering;

fn term(name: &str, weight: u64, orientation: Orientation) -> Term<'_> {
    Term {
        name,
        weight,
        orientation,
    }
}
fn atom(name: &str, probability: u32) -> Atom<'_> {
    Atom { name, probability }
}

#[test]
fn known_weighted_total_and_orientation_are_not_confidence() {
    let terms = [
        term("safe", 3, Orientation::True),
        term("costly", 1, Orientation::False),
    ];
    let atoms = [atom("safe", 800_000), atom("costly", 600_000)];
    let score = compose(&terms, &atoms).unwrap();
    assert_eq!(score.numerator(), 2_800_000);
    assert_eq!(score.weight_sum(), 4);
    assert_eq!(score.millionths_floor(), 700_000);
}

#[test]
fn zero_unit_and_zero_weight_boundaries() {
    for probability in [0, 1, 500_000, 999_999, 1_000_000] {
        for orientation in [Orientation::True, Orientation::False] {
            let score = compose(&[term("x", 1, orientation)], &[atom("x", probability)]).unwrap();
            let expected = if orientation == Orientation::True {
                probability
            } else {
                1_000_000 - probability
            };
            assert_eq!(score.millionths_floor(), expected);
        }
    }
    assert_eq!(
        compose(&[term("x", 0, Orientation::True)], &[atom("x", 1)]),
        Err(Error::ZeroWeights)
    );
    let terms = [
        term("x", 0, Orientation::True),
        term("y", 1, Orientation::True),
    ];
    assert_eq!(
        compose(&terms, &[atom("x", 1_000_001), atom("y", 1)]),
        Err(Error::Probability)
    );
    assert_eq!(
        compose(&terms, &[atom("x", 0), atom("y", 1)])
            .unwrap()
            .millionths_floor(),
        1
    );
}

#[test]
fn ties_and_permutations_never_select_an_action() {
    let terms = [
        term("x", 1, Orientation::True),
        term("y", 1, Orientation::False),
    ];
    let a = [atom("x", 800_000), atom("y", 200_000)];
    let b = [atom("y", 100_000), atom("x", 700_000)];
    for candidates in [
        [
            Candidate {
                name: "a",
                atoms: &a,
                action: 1,
            },
            Candidate {
                name: "b",
                atoms: &b,
                action: 2,
            },
        ],
        [
            Candidate {
                name: "b",
                atoms: &b,
                action: 2,
            },
            Candidate {
                name: "a",
                atoms: &a,
                action: 1,
            },
        ],
    ] {
        assert!(matches!(
            rank(&terms, &candidates),
            Ok(Ranking::Ambiguous { .. })
        ));
    }
    assert_eq!(
        compose(&terms, &a),
        compose(&[terms[1], terms[0]], &[a[1], a[0]])
    );
}

#[test]
fn exact_fraction_beats_rounded_tie_and_later_winner_clears_tie() {
    let terms = [
        term("x", 1, Orientation::True),
        term("y", 2, Orientation::True),
    ];
    let a = [atom("x", 0), atom("y", 0)];
    let b = [atom("x", 1), atom("y", 0)];
    assert_eq!(
        compose(&terms, &a).unwrap().millionths_floor(),
        compose(&terms, &b).unwrap().millionths_floor()
    );
    let candidates = [
        Candidate {
            name: "a",
            atoms: &a,
            action: 0,
        },
        Candidate {
            name: "b",
            atoms: &a,
            action: 1,
        },
        Candidate {
            name: "c",
            atoms: &b,
            action: 2,
        },
    ];
    match rank(&terms, &candidates).unwrap() {
        Ranking::Unique { candidate, .. } => assert_eq!(candidate.action, 2),
        _ => panic!("exact non-tie was lost"),
    }
}

#[test]
fn malformed_loser_duplicate_missing_extra_names_and_probability_refused() {
    let terms = [
        term("x", 1, Orientation::True),
        term("y", 1, Orientation::True),
    ];
    for atoms in [
        vec![atom("x", 1)],
        vec![atom("x", 1), atom("z", 1)],
        vec![atom("x", 1), atom("x", 1)],
        vec![atom("x", 1), atom("y", u32::MAX)],
        vec![atom("", 1), atom("y", 1)],
        vec![atom("x", 1), atom("y", 1), atom("z", 1)],
    ] {
        assert!(compose(&terms, &atoms).is_err());
        let good = [atom("x", 1_000_000), atom("y", 1_000_000)];
        let candidates = [
            Candidate {
                name: "good",
                atoms: &good,
                action: 1,
            },
            Candidate {
                name: "bad",
                atoms: &atoms,
                action: 2,
            },
        ];
        assert!(rank(&terms, &candidates).is_err());
    }
    assert_eq!(
        compose(&[terms[0], terms[0]], &[atom("x", 1), atom("y", 1)]),
        Err(Error::Duplicate)
    );
    let long = "x".repeat(MAX_NAME_BYTES + 1);
    assert_eq!(
        compose(&[term(&long, 1, Orientation::True)], &[atom(&long, 1)]),
        Err(Error::Name)
    );
    let good = [atom("x", 1), atom("y", 1)];
    let candidates = [
        Candidate {
            name: "same",
            atoms: &good,
            action: (),
        },
        Candidate {
            name: "same",
            atoms: &good,
            action: (),
        },
    ];
    assert!(matches!(rank(&terms, &candidates), Err(Error::Duplicate)));
}

#[test]
fn checked_product_sum_and_weight_overflow() {
    assert_eq!(
        compose(&[term("x", u64::MAX, Orientation::True)], &[atom("x", 2)]),
        Err(Error::Overflow)
    );
    let terms = [
        term("x", u64::MAX, Orientation::True),
        term("y", 1, Orientation::True),
    ];
    assert_eq!(
        compose(&terms, &[atom("x", 0), atom("y", 0)]),
        Err(Error::Overflow)
    );
    let half = u64::MAX / 2;
    let terms = [
        term("x", half, Orientation::True),
        term("y", half, Orientation::True),
    ];
    assert_eq!(
        compose(&terms, &[atom("x", 2), atom("y", 2)]),
        Err(Error::Overflow)
    );
    let max = compose(&[term("x", u64::MAX, Orientation::True)], &[atom("x", 1)]).unwrap();
    let unit = compose(&[term("x", 1, Orientation::True)], &[atom("x", 1)]).unwrap();
    assert_eq!(max.compare(unit), Ordering::Equal);
}

#[test]
fn counts_are_bounded_before_any_content_processing() {
    let terms = vec![term("", 0, Orientation::True); MAX_COMPONENTS + 1];
    assert_eq!(compose(&terms, &[]), Err(Error::Count));
    let atoms = vec![atom("", u32::MAX); MAX_COMPONENTS + 1];
    assert_eq!(
        compose(&[term("x", 1, Orientation::True)], &atoms),
        Err(Error::Count)
    );
    let candidates: Vec<_> = (0..=MAX_CANDIDATES)
        .map(|_| Candidate {
            name: "",
            atoms: &[][..],
            action: (),
        })
        .collect();
    assert!(matches!(rank(&[], &candidates), Err(Error::Count)));
    assert_eq!(compose(&[], &[]), Err(Error::Count));
    let names: Vec<_> = (0..MAX_COMPONENTS).map(|i| format!("atom{i}")).collect();
    let terms: Vec<_> = names
        .iter()
        .map(|n| term(n, 1, Orientation::True))
        .collect();
    let atoms: Vec<_> = names.iter().map(|n| atom(n, 1_000_000)).collect();
    assert_eq!(
        compose(&terms, &atoms).unwrap().millionths_floor(),
        1_000_000
    );
}

#[test]
fn deterministic_integer_reference_cases() {
    for weight in 1..30 {
        for probability in [0, 1, 333_333, 500_000, 999_999, 1_000_000] {
            let terms = [
                term("a", weight, Orientation::False),
                term("b", 31 - weight, Orientation::True),
            ];
            let atoms = [atom("b", probability), atom("a", probability)];
            let score = compose(&terms, &atoms).unwrap();
            let reference = weight * u64::from(1_000_000 - probability)
                + (31 - weight) * u64::from(probability);
            assert_eq!(score.numerator(), reference);
            assert_eq!(score.millionths_floor(), (reference / 31) as u32);
        }
    }
}
