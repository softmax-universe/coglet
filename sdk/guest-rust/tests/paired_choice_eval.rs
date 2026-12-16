use coglet_guest_rust::{decision::ChoiceAnswer, paired_choice_eval::*};

const PROBS: [(&str, u32); 2] = [("a", 500_000), ("b", 500_000)];
const CASES: [Case<'static>; 4] = [case("win"), case("tie"), case("loss"), case("abstain")];
const fn case(id: &'static str) -> Case<'static> {
    Case {
        id,
        input: b"exact recorded input",
        candidates: &["a", "b"],
        outcomes: &[("a", -1), ("b", 1)],
    }
}
fn record(id: &'static str, choice: Option<&'static str>) -> RecordedChoice<'static> {
    RecordedChoice {
        case_id: id,
        input: b"exact recorded input",
        answer: choice.map(|choice| ChoiceAnswer {
            choice,
            probabilities: &PROBS,
            confidence: 0,
        }),
    }
}

#[test]
fn exact_pairing() {
    let left = [
        record("win", Some("b")),
        record("tie", Some("a")),
        record("loss", Some("a")),
        record("abstain", None),
    ];
    let right = [
        record("abstain", Some("a")),
        record("loss", Some("b")),
        record("win", Some("a")),
        record("tie", Some("a")),
    ];
    let report = evaluate(&CASES, &left, &right).unwrap();
    assert_eq!(
        (
            report.comparable,
            report.wins,
            report.ties,
            report.losses,
            report.abstain,
            report.unknown
        ),
        (3, 1, 1, 1, 1, 0)
    );
    assert_eq!(
        report.rows.iter().map(|r| r.case_id).collect::<Vec<_>>(),
        ["abstain", "loss", "tie", "win"]
    );
    assert_eq!(
        report.rows.iter().map(|r| r.verdict).collect::<Vec<_>>(),
        [Verdict::Abstain, Verdict::Loss, Verdict::Tie, Verdict::Win]
    );
}

#[test]
fn missing_pair_unknown() {
    let cases = [
        case("left"),
        case("right"),
        case("neither"),
        Case {
            outcomes: &[("a", -1)],
            ..case("outcome")
        },
    ];
    let left = [record("left", Some("b")), record("outcome", Some("b"))];
    let right = [record("right", None), record("outcome", Some("a"))];
    let report = evaluate(&cases, &left, &right).unwrap();
    assert_eq!(
        (report.comparable, report.unknown, report.abstain),
        (0, 4, 0)
    );
    assert_eq!((report.missing_left, report.missing_right), (2, 2));
    assert_eq!(
        (report.missing_left_outcome, report.missing_right_outcome),
        (1, 0)
    );
    assert_eq!(evaluate(&cases, &[], &[]).unwrap().unknown, 4);
}

#[test]
fn illegal_choice_refuses() {
    let cases = [case("case")];
    let illegal = [record("case", Some("unoffered"))];
    assert_eq!(evaluate(&cases, &illegal, &[]), Err(EvalError::Answer));
    let valid = [record("case", Some("a"))];
    assert_eq!(evaluate(&cases, &valid, &illegal), Err(EvalError::Answer));
}

#[test]
fn duplicate_case_refuses() {
    let cases = [case("case"), case("case")];
    assert_eq!(evaluate(&cases, &[], &[]), Err(EvalError::DuplicateCase));
    let duplicate = [record("case", None), record("case", Some("a"))];
    assert_eq!(
        evaluate(&cases[..1], &duplicate, &[]),
        Err(EvalError::DuplicateCase)
    );
    assert_eq!(
        evaluate(&cases[..1], &[], &duplicate),
        Err(EvalError::DuplicateCase)
    );
}

#[test]
fn replay_identical() {
    let cases = [case("case")];
    let left = [record("case", Some("b"))];
    let right = [record("case", Some("a"))];
    assert_eq!(
        evaluate(&cases, &left, &right),
        evaluate(&cases, &left, &right)
    );
    assert_eq!(left[0].answer.unwrap().choice, "b");
    assert_eq!(left[0].input, cases[0].input);
}

#[test]
fn malformed_confidence_and_distribution_refuse() {
    let cases = [case("case")];
    for (probabilities, confidence) in [
        (&PROBS[..], 1_000_001),
        (&[("a", 0), ("b", 0)][..], 0),
        (&[("a", u32::MAX), ("b", u32::MAX)][..], 0),
        (&[("a", 500_000), ("a", 500_000)][..], 0),
        (&[("a", 500_000), ("c", 500_000)][..], 0),
        (&[("a", 1_000_000)][..], 0),
    ] {
        let records = [RecordedChoice {
            answer: Some(ChoiceAnswer {
                choice: "a",
                probabilities,
                confidence,
            }),
            ..record("case", None)
        }];
        assert_eq!(evaluate(&cases, &records, &[]), Err(EvalError::Answer));
    }
    let valid_tie = [record("case", Some("b"))];
    assert_eq!(evaluate(&cases, &valid_tie, &valid_tie).unwrap().ties, 1);
}

#[test]
fn mismatched_identity_or_input_refuses() {
    let cases = [case("Case")];
    assert_eq!(
        evaluate(&cases, &[record("case", None)], &[]),
        Err(EvalError::UnknownCase)
    );
    let mismatch = [RecordedChoice {
        input: b"different",
        ..record("Case", None)
    }];
    assert_eq!(
        evaluate(&cases, &mismatch, &[]),
        Err(EvalError::MismatchedInput)
    );
}

#[test]
fn menu_and_outcome_validation_is_atomic() {
    for (candidates, outcomes, expected) in [
        (&["a"][..], &[("a", 0)][..], EvalError::Menu),
        (&["a", "a"][..], &[("a", 0)][..], EvalError::Menu),
        (&["a", "b"][..], &[("c", 0)][..], EvalError::Outcome),
        (
            &["a", "b"][..],
            &[("a", 0), ("a", 0)][..],
            EvalError::Outcome,
        ),
        (&["a", "b"][..], &[("a", i32::MIN)][..], EvalError::Outcome),
        (&["a", "b"][..], &[("a", 1_000_001)][..], EvalError::Outcome),
    ] {
        let cases = [
            case("valid"),
            Case {
                candidates,
                outcomes,
                ..case("bad")
            },
        ];
        assert_eq!(
            evaluate(
                &cases,
                &[record("valid", Some("a"))],
                &[record("valid", Some("a"))]
            ),
            Err(expected)
        );
    }
}

#[test]
fn count_byte_and_range_bounds() {
    assert_eq!(evaluate(&[], &[], &[]), Err(EvalError::Empty));
    assert_eq!(
        evaluate(&vec![case("case"); MAX_CASES + 1], &[], &[]),
        Err(EvalError::Bound)
    );
    assert_eq!(
        evaluate(
            &[case("case")],
            &vec![record("case", None); MAX_CASES + 1],
            &[]
        ),
        Err(EvalError::Bound)
    );
    assert_eq!(
        evaluate(
            &[case("case")],
            &[],
            &vec![record("case", None); MAX_CASES + 1]
        ),
        Err(EvalError::Bound)
    );
    let input = vec![0; MAX_BYTES];
    assert_eq!(
        evaluate(
            &[Case {
                input: &input,
                ..case("case")
            }],
            &[],
            &[]
        ),
        Err(EvalError::Bound)
    );
    let long = "a".repeat(MAX_LABEL_BYTES + 1);
    assert_eq!(
        evaluate(
            &[Case {
                id: &long,
                ..case("case")
            }],
            &[],
            &[]
        ),
        Err(EvalError::Label)
    );
    let extremes = [Case {
        outcomes: &[("a", -MAX_OUTCOME), ("b", MAX_OUTCOME)],
        ..case("case")
    }];
    assert_eq!(
        evaluate(
            &extremes,
            &[record("case", Some("b"))],
            &[record("case", Some("a"))]
        )
        .unwrap()
        .wins,
        1
    );
}

#[test]
fn full_case_count_is_supported_and_order_independent() {
    let ids: Vec<_> = (0..MAX_CASES).map(|i| format!("case-{i}")).collect();
    let cases: Vec<_> = ids
        .iter()
        .map(|id| Case {
            id,
            ..case("unused")
        })
        .collect();
    let records: Vec<_> = ids
        .iter()
        .map(|id| RecordedChoice {
            case_id: id,
            ..record("unused", Some("a"))
        })
        .collect();
    let mut reversed = records.clone();
    reversed.reverse();
    assert_eq!(
        evaluate(&cases, &records, &records),
        evaluate(&cases, &reversed, &records)
    );
    assert_eq!(
        evaluate(&cases, &records, &reversed).unwrap().ties as usize,
        MAX_CASES
    );
}
