use coglet_surface_rust::decision::{AnswerError, ChoiceAnswer, Escalation};
use coglet_surface_rust::paired_choice_eval::{
    ChoicePair, CollectError, MAX_BYTES, MAX_PAIRS, RecordedChoice, collect,
};
use std::io::Write;
use std::process::{Command, Stdio};

const FORWARD: [(&str, ()); 2] = [("wait", ()), ("go", ())];
const REVERSE: [(&str, ()); 2] = [("go", ()), ("wait", ())];
const DIST: [(&str, u32); 2] = [("wait", 500_000), ("go", 500_000)];

fn answer(choice: &str) -> ChoiceAnswer<'_> {
    ChoiceAnswer {
        choice,
        confidence: 0,
        probabilities: &DIST,
    }
}

fn pair() -> ChoicePair<'static, ()> {
    ChoicePair {
        forward: RecordedChoice {
            case_id: "case-1",
            input: b"original state",
            candidates: &FORWARD,
            answer: Ok(answer("wait")),
        },
        reverse: RecordedChoice {
            case_id: "case-1",
            input: b"original state",
            candidates: &REVERSE,
            answer: Ok(answer("go")),
        },
        correct: "wait",
    }
}

#[test]
fn reversal_preserves_ids_ties_and_low_confidence_without_routing() {
    let p = pair();
    let jsonl = collect(&[p]).unwrap();
    let rows: Vec<serde_json::Value> = jsonl
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(rows[0]["choice"], "wait");
    assert_eq!(rows[1]["choice"], "go");
    assert_eq!(rows[0]["candidates"], serde_json::json!(["wait", "go"]));
    assert_eq!(rows[1]["candidates"], serde_json::json!(["go", "wait"]));
    assert_eq!(rows[0].as_object().unwrap().len(), 5);
    // Choices are not inferred from the distribution (both picks have tied mass).
    let mut same = p;
    same.reverse.answer = Ok(answer("wait"));
    assert!(collect(&[same]).unwrap().contains("\"choice\":\"wait\""));
}

#[test]
fn refuses_mismatched_cases_menus_truth_and_input_atomically() {
    let original = pair();
    let mut p = original;
    p.reverse.case_id = "other";
    assert_eq!(collect(&[p]), Err(CollectError::MismatchedCase));
    p = original;
    p.reverse.input = b"changed state";
    assert_eq!(collect(&[p]), Err(CollectError::MismatchedInput));
    p = original;
    p.reverse.candidates = &FORWARD;
    assert_eq!(collect(&[p]), Err(CollectError::MismatchedMenu));
    p = original;
    p.correct = "absent";
    assert_eq!(collect(&[p]), Err(CollectError::Correct));
    assert_eq!(
        collect(&[original, original]),
        Err(CollectError::DuplicateCase)
    );
    p.forward.case_id = "case-2";
    p.reverse.case_id = "case-2";
    // A valid first pair never escapes when the second fails.
    assert_eq!(collect(&[original, p]), Err(CollectError::Correct));
}

#[test]
fn refuses_malformed_failed_and_incomplete_distributions() {
    let bad: &[&[(&str, u32)]] = &[
        &[],
        &[("wait", 1_000_000)],
        &[("wait", 500_000), ("wait", 500_000)],
        &[("wait", 500_000), ("absent", 500_000)],
        &[("wait", 500_000), ("go", 499_999)],
        &[("wait", 1_000_001), ("go", 0)],
        &[("wait", u32::MAX), ("go", u32::MAX)],
    ];
    for probabilities in bad {
        let mut p = pair();
        p.reverse.answer = Ok(ChoiceAnswer {
            probabilities,
            ..answer("go")
        });
        assert_eq!(
            collect(&[p]),
            Err(CollectError::Answer(Escalation::Malformed))
        );
    }
    for (error, expected) in [
        (AnswerError::Malformed, Escalation::Malformed),
        (AnswerError::Backend, Escalation::Backend),
    ] {
        let mut p = pair();
        p.reverse.answer = Err(error);
        assert_eq!(collect(&[p]), Err(CollectError::Answer(expected)));
    }
    let mut p = pair();
    p.forward.answer = Ok(ChoiceAnswer {
        confidence: 1_000_001,
        ..answer("wait")
    });
    assert_eq!(
        collect(&[p]),
        Err(CollectError::Answer(Escalation::Malformed))
    );
    p.forward.answer = Ok(answer("absent"));
    assert_eq!(
        collect(&[p]),
        Err(CollectError::Answer(Escalation::UnofferedChoice))
    );
    // Integer-only projections cannot carry nonfinite/negative/fractional values.
    for raw in [
        "NaN",
        "Infinity",
        "-Infinity",
        "1e999",
        "-1",
        "0.5",
        "4294967296",
    ] {
        assert!(serde_json::from_str::<u32>(raw).is_err(), "{raw}");
    }
}

#[test]
fn unicode_scalar_identity_and_report_labels() {
    let f = [("é", ()), ("e\u{301}", ()), ("🦀\n\u{2028}", ())];
    let r = [f[2], f[1], f[0]];
    let d = [(f[2].0, 200_000), (f[0].0, 400_000), (f[1].0, 400_000)];
    let mut p = pair();
    p.forward.candidates = &f;
    p.reverse.candidates = &r;
    p.forward.answer = Ok(ChoiceAnswer {
        choice: f[0].0,
        confidence: 1_000_000,
        probabilities: &d,
    });
    p.reverse.answer = Ok(ChoiceAnswer {
        choice: f[1].0,
        ..p.forward.answer.unwrap()
    });
    p.correct = f[0].0;
    assert_eq!(collect(&[p]).unwrap().lines().count(), 2);
    let at_limit = "🦀".repeat(128);
    p.forward.case_id = &at_limit;
    p.reverse.case_id = &at_limit;
    assert!(collect(&[p]).is_ok());
    for invalid in [String::new(), " ".into(), "\u{1c}".into(), "x".repeat(129)] {
        let mut invalid_pair = p;
        invalid_pair.forward.case_id = &invalid;
        assert_eq!(collect(&[invalid_pair]), Err(CollectError::Label));
    }
    let duplicate = [("wait", ()), ("wait", ())];
    let mut p = pair();
    p.forward.candidates = &duplicate;
    assert_eq!(collect(&[p]), Err(CollectError::Menu));
}

#[test]
fn two_and_255_menu_boundaries() {
    assert!(collect(&[pair()]).is_ok());
    for size in [0, 1, 255, 256] {
        let ids: Vec<_> = (0..size).map(|i| format!("id-{i}")).collect();
        let f: Vec<_> = ids.iter().map(|id| (id.as_str(), ())).collect();
        let r: Vec<_> = f.iter().copied().rev().collect();
        let d: Vec<_> = ids
            .iter()
            .enumerate()
            .map(|(i, id)| (id.as_str(), if i == 0 { 1_000_000 } else { 0 }))
            .collect();
        let a = ChoiceAnswer {
            choice: "id-0",
            confidence: 1_000_000,
            probabilities: &d,
        };
        let mut p = pair();
        p.forward.candidates = &f;
        p.reverse.candidates = &r;
        p.forward.answer = Ok(a);
        p.reverse.answer = Ok(a);
        p.correct = "id-0";
        if size == 255 {
            assert!(collect(&[p]).is_ok());
        } else {
            assert_eq!(collect(&[p]), Err(CollectError::Menu));
        }
    }
}

#[test]
fn bounded_batches_and_original_input_bytes() {
    assert_eq!(collect::<()>(&[]), Err(CollectError::Empty));
    assert_eq!(
        collect(&vec![pair(); MAX_PAIRS + 1]),
        Err(CollectError::Bound)
    );
    let ids: Vec<_> = (0..MAX_PAIRS).map(|i| format!("case-{i}")).collect();
    let pairs: Vec<_> = ids
        .iter()
        .map(|id| {
            let mut p = pair();
            p.forward.case_id = id;
            p.reverse.case_id = id;
            p
        })
        .collect();
    assert_eq!(collect(&pairs).unwrap().lines().count(), MAX_PAIRS * 2);
    let input = vec![0; MAX_BYTES / 2];
    let mut p = pair();
    p.forward.input = &input;
    p.reverse.input = &input;
    assert!(collect(&[p]).is_ok());
    let over = vec![0; MAX_BYTES / 2 + 1];
    p.reverse.input = &over;
    assert_eq!(collect(&[p]), Err(CollectError::Bound));
    // Output is independently bounded, even with no original input bytes.
    let labels: Vec<_> = (0..255)
        .map(|i| format!("{i:03}{}", "🦀".repeat(125)))
        .collect();
    let f: Vec<_> = labels.iter().map(|s| (s.as_str(), ())).collect();
    let r: Vec<_> = f.iter().copied().rev().collect();
    let d: Vec<_> = labels
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), if i == 0 { 1_000_000 } else { 0 }))
        .collect();
    let a = ChoiceAnswer {
        choice: &labels[0],
        confidence: 0,
        probabilities: &d,
    };
    let pairs: Vec<_> = ids[..20]
        .iter()
        .map(|id| ChoicePair {
            forward: RecordedChoice {
                case_id: id,
                input: b"",
                candidates: &f,
                answer: Ok(a),
            },
            reverse: RecordedChoice {
                case_id: id,
                input: b"",
                candidates: &r,
                answer: Ok(a),
            },
            correct: &labels[0],
        })
        .collect();
    assert_eq!(collect(&pairs), Err(CollectError::Bound));
}

fn report(jsonl: &str) -> serde_json::Value {
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/decision-eval/report.py");
    let mut child = Command::new("python3")
        .arg(script)
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(jsonl.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn actual_offline_report_worse_pick_fixture_replay_and_unchanged_inputs() {
    let first = pair(); // one correct + one incorrect => zero
    let mut second = pair();
    second.forward.case_id = "case-2";
    second.reverse.case_id = "case-2";
    second.reverse.answer = Ok(answer("wait")); // both correct => one
    let pairs = [first, second];
    let before = format!("{pairs:?}");
    let jsonl = collect(&pairs).unwrap();
    assert_eq!(jsonl, collect(&pairs).unwrap());
    assert_eq!(before, format!("{pairs:?}"));
    let result = report(&jsonl);
    assert_eq!(
        result["summary"],
        serde_json::json!({
            "records":4, "cases":2, "complete_pairs":2, "forward_records":2,
            "reverse_records":2, "worse_correct_cases":1, "worse_accuracy":0.5, "disagreements":1
        })
    );
    assert_eq!(result, report(&collect(&[second, first]).unwrap()));
    let mut bad = pairs;
    bad[1].reverse.answer = Err(AnswerError::Backend);
    let before = format!("{bad:?}");
    assert!(collect(&bad).is_err());
    assert_eq!(before, format!("{bad:?}"));
}
