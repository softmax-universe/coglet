use coglet_guest_rust::calibration_records::*;
use coglet_guest_rust::decision::{ChoiceAnswer, LegalMenu};
use coglet_guest_rust::score::{OrderedScore, ScoreAnswer};
use serde_json::{Value, json};

fn identity() -> Identity {
    Identity {
        scope: "caller/one".into(),
        question: "route".into(),
        version: "v1".into(),
    }
}
fn provenance() -> Provenance {
    Provenance {
        recording: "answer/1".into(),
        state_ref: "state/1".into(),
    }
}
fn store() -> Collector {
    Collector::new("caller/one", 8, 32768).unwrap()
}
fn choice(c: &mut Collector, id: &str) -> Result<(), Error> {
    // A non-argmax answer with independently reported low confidence is valid.
    let entries = [("wait", ()), ("go", ())];
    c.record_choice(
        id,
        &identity(),
        &provenance(),
        &LegalMenu::new(&entries).unwrap(),
        ChoiceAnswer {
            choice: "wait",
            probabilities: &[("go", 900000), ("wait", 100000)],
            confidence: 1,
        },
    )
}
fn score(c: &mut Collector, id: &str) -> Result<(), Error> {
    let entries = [("low", ()), ("high", ())];
    c.record_score(
        id,
        &identity(),
        &provenance(),
        &OrderedScore::new(&entries).unwrap(),
        ScoreAnswer {
            ordinal: 1,
            probabilities: &[("high", 500000), ("low", 500000)],
            confidence: 850000,
        },
    )
}
fn outcome(id: &str, label: Label) -> Outcome {
    Outcome {
        outcome_id: format!("out/{id}"),
        decision_id: id.into(),
        identity: identity(),
        recording: "label/1".into(),
        label,
        correct: false,
    }
}
fn recorded() -> Collector {
    let mut c = store();
    choice(&mut c, "a").unwrap();
    score(&mut c, "b").unwrap();
    c
}
fn joined() -> Collector {
    let mut c = recorded();
    c.join(&outcome("a", Label::Choice("go".into()))).unwrap();
    c.join(&outcome("b", Label::Score(0))).unwrap();
    c
}
fn document() -> Value {
    serde_json::from_slice(&joined().export().unwrap()).unwrap()
}
fn unchanged(c: &mut Collector, input: &[u8]) {
    let before = c.clone();
    assert!(
        c.import(input).is_err(),
        "accepted {}",
        String::from_utf8_lossy(input)
    );
    assert_eq!(format!("{c:?}"), format!("{before:?}"));
}

#[test]
fn record_join_export_import_is_deterministic_and_preserves_provenance() {
    let bytes = joined().export().unwrap();
    let mut replay = recorded();
    replay.import(&bytes).unwrap();
    assert_eq!(bytes, replay.export().unwrap());
    let value = document();
    assert_eq!(
        value["rows"][0]["decision"]["answer"]["confidence_millionths"],
        1
    );
    assert_eq!(
        value["rows"][0]["decision"]["answer"]["selected"],
        json!({"Choice":"wait"})
    );
    assert_eq!(
        value["rows"][0]["decision"]["provenance"]["state_ref"],
        "state/1"
    );
    assert_eq!(replay.outcome("a").unwrap().correct, false);
    let mut reverse = store();
    score(&mut reverse, "b").unwrap();
    choice(&mut reverse, "a").unwrap();
    reverse.join(&outcome("b", Label::Score(0))).unwrap();
    reverse
        .join(&outcome("a", Label::Choice("go".into())))
        .unwrap();
    assert_eq!(reverse.export().unwrap(), bytes);
    // Reordered input object fields are harmless; output remains canonical.
    let mut replay = recorded();
    replay
        .import(&serde_json::to_vec_pretty(&value).unwrap())
        .unwrap();
    assert_eq!(replay.export().unwrap(), bytes);
}

#[test]
fn copies_caller_inputs_and_never_executes_candidates() {
    fn forbidden() {
        panic!("candidate invoked")
    }
    let entries = [("wait", forbidden as fn()), ("go", forbidden as fn())];
    let menu = LegalMenu::new(&entries).unwrap();
    let mut c = store();
    let mut id = identity();
    let mut p = provenance();
    c.record_choice(
        "a",
        &id,
        &p,
        &menu,
        ChoiceAnswer {
            choice: "go",
            probabilities: &[("wait", 1000000), ("go", 0)],
            confidence: 0,
        },
    )
    .unwrap();
    id.version = "changed".into();
    p.state_ref = "changed".into();
    let mut o = outcome("a", Label::Choice("go".into()));
    // Explicit correctness need not agree with selected-vs-label equality.
    c.join(&o).unwrap();
    o.correct = true;
    assert!(!c.outcome("a").unwrap().correct);
    let value: Value = serde_json::from_slice(&c.export().unwrap()).unwrap();
    assert_eq!(value["rows"][0]["decision"]["identity"]["version"], "v1");
    assert_eq!(
        value["rows"][0]["decision"]["provenance"]["state_ref"],
        "state/1"
    );
}

#[test]
fn duplicates_conflicts_and_missing_decisions_refuse_atomically() {
    let mut c = recorded();
    let before = format!("{c:?}");
    assert_eq!(choice(&mut c, "a"), Err(Error::Duplicate));
    assert_eq!(score(&mut c, "a"), Err(Error::Duplicate));
    assert_eq!(
        c.join(&outcome("missing", Label::Score(0))),
        Err(Error::Missing)
    );
    assert_eq!(format!("{c:?}"), before);
    c.join(&outcome("a", Label::Choice("go".into()))).unwrap();
    let before = format!("{c:?}");
    assert_eq!(
        c.join(&outcome("a", Label::Choice("go".into()))),
        Err(Error::Duplicate)
    );
    let mut o = outcome("b", Label::Score(0));
    o.outcome_id = "out/a".into();
    assert_eq!(c.join(&o), Err(Error::Duplicate));
    assert_eq!(format!("{c:?}"), before);
    let mut c = joined();
    unchanged(&mut c, &joined().export().unwrap());
    let mut empty = store();
    unchanged(&mut empty, &joined().export().unwrap());
}

#[test]
fn exact_scope_question_version_and_label_kind_are_required() {
    let mut c = recorded();
    for field in ["scope", "question", "version"] {
        let mut o = outcome("a", Label::Choice("go".into()));
        match field {
            "scope" => o.identity.scope.push(' '),
            "question" => o.identity.question.push(' '),
            _ => o.identity.version.push(' '),
        }
        let before = format!("{c:?}");
        assert_eq!(c.join(&o), Err(Error::Mismatch));
        assert_eq!(format!("{c:?}"), before);
    }
    for o in [
        outcome("a", Label::Score(0)),
        outcome("b", Label::Choice("high".into())),
        outcome("a", Label::Choice("other".into())),
        outcome("b", Label::Score(2)),
    ] {
        assert_eq!(c.join(&o), Err(Error::Invalid));
    }
    let entries = [("a", ()), ("b", ())];
    let mut id = identity();
    id.scope = "caller/two".into();
    assert_eq!(
        c.record_choice(
            "c",
            &id,
            &provenance(),
            &LegalMenu::new(&entries).unwrap(),
            ChoiceAnswer {
                choice: "a",
                probabilities: &[("a", 0), ("b", 1000000)],
                confidence: 1
            }
        ),
        Err(Error::Mismatch)
    );
}

#[test]
fn rejects_malformed_recorded_answers_without_changing_state() {
    let entries = [("a", ()), ("b", ())];
    let menu = LegalMenu::new(&entries).unwrap();
    let scale = OrderedScore::new(&entries).unwrap();
    let mut c = recorded();
    let before = format!("{c:?}");
    for (selected, probs, confidence) in [
        ("other", vec![("a", 500000), ("b", 500000)], 1),
        ("a", vec![("a", 500000), ("a", 500000)], 1),
        ("a", vec![("a", 500000), ("b", 499999)], 1),
        ("a", vec![("a", 1000001), ("b", 0)], 1),
        ("a", vec![("a", 0), ("b", 1000000)], 1000001),
        ("a", vec![("a", 1000000)], 1),
    ] {
        assert_eq!(
            c.record_choice(
                "bad",
                &identity(),
                &provenance(),
                &menu,
                ChoiceAnswer {
                    choice: selected,
                    probabilities: &probs,
                    confidence
                }
            ),
            Err(Error::Invalid)
        );
    }
    for (ordinal, confidence) in [(2, 1), (usize::MAX, 1), (0, 1000001)] {
        assert_eq!(
            c.record_score(
                "bad",
                &identity(),
                &provenance(),
                &scale,
                ScoreAnswer {
                    ordinal,
                    probabilities: &[("a", 500000), ("b", 500000)],
                    confidence
                }
            ),
            Err(Error::Invalid)
        );
    }
    assert_eq!(format!("{c:?}"), before);
}

#[test]
fn import_rejects_unknown_missing_duplicate_fields_and_partial_rows() {
    let good = joined().export().unwrap();
    let value = document();
    for path in [
        "",
        "/rows/0",
        "/rows/0/decision",
        "/rows/0/decision/identity",
        "/rows/0/decision/provenance",
        "/rows/0/decision/answer",
        "/rows/0/outcome",
        "/rows/0/outcome/identity",
    ] {
        let object = value.pointer(path).unwrap().as_object().unwrap();
        for key in object.keys() {
            let mut v = value.clone();
            v.pointer_mut(path)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove(key);
            unchanged(&mut recorded(), &serde_json::to_vec(&v).unwrap());
        }
        let mut v = value.clone();
        v.pointer_mut(path)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("unknown".into(), json!(0));
        unchanged(&mut recorded(), &serde_json::to_vec(&v).unwrap());
    }
    let s = String::from_utf8(good).unwrap();
    for bad in [
        s.replacen("\"format\":1", "\"format\":1,\"format\":1", 1),
        s.replacen(
            "\"correct\":false",
            "\"correct\":false,\"correct\":false",
            1,
        ),
        s.replacen("\"outcome\":{", "\"outcome\":null,\"extra\":{", 1),
        format!("{s} garbage"),
        s[..s.len() - 1].to_string(),
    ] {
        unchanged(&mut recorded(), bad.as_bytes());
    }
    unchanged(&mut recorded(), b"\xff");
    unchanged(&mut recorded(), b"[]");
    let mut v = value;
    v["rows"][1]["outcome"] = Value::Null;
    unchanged(&mut recorded(), &serde_json::to_vec(&v).unwrap());
}

#[test]
fn positional_struct_arrays_are_not_record_objects() {
    let paths = [
        "/rows/0",
        "/rows/0/decision",
        "/rows/0/decision/identity",
        "/rows/0/decision/provenance",
        "/rows/0/decision/answer",
        "/rows/0/outcome",
        "/rows/0/outcome/identity",
    ];
    // Arrays in declaration order could otherwise satisfy derived Deserialize.
    let fields: &[&[&str]] = &[
        &["decision", "outcome"],
        &["decision_id", "identity", "provenance", "answer"],
        &["scope", "question", "version"],
        &["recording", "state_ref"],
        &[
            "labels",
            "selected",
            "probabilities",
            "confidence_millionths",
        ],
        &[
            "outcome_id",
            "decision_id",
            "identity",
            "recording",
            "label",
            "correct",
        ],
        &["scope", "question", "version"],
    ];
    for (path, fields) in paths.iter().zip(fields) {
        let mut v = document();
        let array = fields
            .iter()
            .map(|key| v.pointer(path).unwrap()[*key].clone())
            .collect();
        *v.pointer_mut(path).unwrap() = Value::Array(array);
        unchanged(&mut recorded(), &serde_json::to_vec(&v).unwrap());
    }
    let v = document();
    let array = json!([v["format"], v["scope"], v["rows"]]);
    unchanged(&mut recorded(), &serde_json::to_vec(&array).unwrap());
}

#[test]
fn imports_refuse_bool_float_nonfinite_and_out_of_range_numbers() {
    for path in [
        "/format",
        "/rows/0/decision/answer/confidence_millionths",
        "/rows/0/decision/answer/probabilities/0",
        "/rows/1/decision/answer/selected/Score",
        "/rows/1/outcome/label/Score",
    ] {
        for raw in [
            "true",
            "false",
            "-1",
            "0.5",
            "1.0",
            "null",
            "NaN",
            "Infinity",
            "1e999",
            "18446744073709551616",
            "1000001",
        ] {
            let mut v = document();
            *v.pointer_mut(path).unwrap() = json!("RAW_NUMBER");
            let s = serde_json::to_string(&v)
                .unwrap()
                .replace("\"RAW_NUMBER\"", raw);
            unchanged(&mut recorded(), s.as_bytes());
        }
    }
    for bad in [json!(0), json!(1), json!("false"), Value::Null] {
        let mut v = document();
        v["rows"][0]["outcome"]["correct"] = bad;
        unchanged(&mut recorded(), &serde_json::to_vec(&v).unwrap());
    }
}

#[test]
fn tampered_provenance_and_late_conflicts_do_not_partially_import() {
    for path in [
        "/scope",
        "/rows/1/decision/decision_id",
        "/rows/1/decision/identity/scope",
        "/rows/1/decision/identity/question",
        "/rows/1/decision/identity/version",
        "/rows/1/decision/provenance/recording",
        "/rows/1/decision/provenance/state_ref",
        "/rows/1/decision/answer/labels/0",
        "/rows/1/outcome/decision_id",
        "/rows/1/outcome/identity/version",
    ] {
        let mut v = document();
        *v.pointer_mut(path).unwrap() = json!("tampered");
        unchanged(&mut recorded(), &serde_json::to_vec(&v).unwrap());
    }
    for path in [
        "/rows/1/decision/answer/confidence_millionths",
        "/rows/1/decision/answer/probabilities/0",
        "/rows/1/decision/answer/selected/Score",
    ] {
        let mut v = document();
        *v.pointer_mut(path).unwrap() = json!(0);
        unchanged(&mut recorded(), &serde_json::to_vec(&v).unwrap());
    }
    let mut v = document();
    v["rows"][1]["outcome"]["outcome_id"] = json!("out/a");
    unchanged(&mut recorded(), &serde_json::to_vec(&v).unwrap());
    let mut v = document();
    let first = v["rows"][0].clone();
    v["rows"].as_array_mut().unwrap().push(first);
    unchanged(&mut recorded(), &serde_json::to_vec(&v).unwrap());
}

#[test]
fn finite_row_utf8_and_serialized_byte_limits_are_atomic() {
    assert!(Collector::new("x", 0, MAX_BYTES).is_err());
    assert!(Collector::new("x", MAX_ROWS + 1, MAX_BYTES).is_err());
    assert!(Collector::new("x", 1, MAX_BYTES + 1).is_err());
    assert!(Collector::new("x", 1, 1).is_err());
    let mut c = Collector::new("caller/one", 1, 32768).unwrap();
    choice(&mut c, "a").unwrap();
    let before = format!("{c:?}");
    assert_eq!(score(&mut c, "b"), Err(Error::Limit));
    assert_eq!(format!("{c:?}"), before);
    let unicode = "😀".repeat(256);
    assert_eq!(unicode.len(), MAX_TEXT_BYTES);
    let mut c = store();
    choice(&mut c, &unicode).unwrap();
    assert_eq!(choice(&mut c, &(unicode + "a")), Err(Error::Invalid));
    assert_eq!(choice(&mut c, ""), Err(Error::Invalid));
    let mut c = store();
    choice(&mut c, "é").unwrap();
    choice(&mut c, "e\u{301}").unwrap();
    assert_eq!(c.len(), 2);
    assert_eq!(c.export(), Err(Error::Pending));
    let bytes = joined().export().unwrap();
    let mut exact = Collector::new("caller/one", 2, bytes.len()).unwrap();
    choice(&mut exact, "a").unwrap();
    score(&mut exact, "b").unwrap();
    exact.import(&bytes).unwrap();
    assert_eq!(exact.export().unwrap(), bytes);
    let mut short = Collector::new("caller/one", 2, bytes.len() - 1).unwrap();
    choice(&mut short, "a").unwrap();
    score(&mut short, "b").unwrap();
    unchanged(&mut short, &bytes);
    short
        .join(&outcome("a", Label::Choice("go".into())))
        .unwrap();
    let before = format!("{short:?}");
    assert_eq!(
        short.join(&outcome("b", Label::Score(0))),
        Err(Error::Limit)
    );
    assert_eq!(format!("{short:?}"), before);
    let mut v = document();
    let first = v["rows"][0].clone();
    v["rows"].as_array_mut().unwrap().push(first);
    let mut c = Collector::new("caller/one", 2, MAX_BYTES).unwrap();
    choice(&mut c, "a").unwrap();
    score(&mut c, "b").unwrap();
    unchanged(&mut c, &serde_json::to_vec(&v).unwrap());
}

#[test]
fn empty_export_is_explicit_and_pending_is_not_silently_dropped() {
    let mut c = store();
    assert!(c.is_empty());
    let empty = c.export().unwrap();
    c.import(&empty).unwrap();
    assert_eq!(c.export().unwrap(), empty);
    choice(&mut c, "a").unwrap();
    assert_eq!(c.export(), Err(Error::Pending));
    c.join(&outcome("a", Label::Choice("wait".into()))).unwrap();
    assert!(c.export().is_ok());
}
