use coglet_guest_rust::decision::{
    AnswerError, Fallback, LegalMenu, MenuError, Probability, Selection,
};
use coglet_guest_rust::recorded_choice::RecordedChoiceMenu;
use serde_json::{Value, json};

const FIXTURE: &[u8] = br#"{"answers":{"move":{"kind":"choice","choice":"east","probabilities":{"east":800000,"wait":200000},"confidence":800000}},"usage":{"input_tokens":0,"cost_microunits":0}}"#;
fn threshold(n: u32) -> Probability {
    Probability::new(n).unwrap()
}
fn route(bytes: &[u8], n: u32) -> Selection<'static, u8> {
    static CANDIDATES: [(&str, u8); 2] = [("wait", 0), ("east", 1)];
    LegalMenu::new(&CANDIDATES)
        .unwrap()
        .select_recorded_choice("move", Ok(bytes), threshold(n))
}
fn malformed(v: Value) {
    assert_eq!(
        route(&serde_json::to_vec(&v).unwrap(), 0),
        Selection::Fallback(Fallback::Malformed)
    );
}

#[test]
fn host_choice_bytes_select_original_nonclone_candidate() {
    struct Candidate(String); // deliberately no Clone or Eq
    let candidates = [
        ("wait", Candidate("hold".into())),
        ("east", Candidate("step".into())),
    ];
    let menu = LegalMenu::new(&candidates).unwrap();
    let bytes = FIXTURE.to_vec();
    let before = bytes.clone();
    for _ in 0..10 {
        match menu.select_recorded_choice("move", Ok(&bytes), threshold(800_000)) {
            Selection::Selected(candidate) => assert!(std::ptr::eq(candidate, &candidates[1].1)),
            Selection::Fallback(reason) => panic!("unexpected {reason:?}"),
        }
    }
    assert_eq!(bytes, before);
    assert_eq!(candidates[0].1.0, "hold");
    assert_eq!(candidates[1].1.0, "step");
}

#[test]
fn threshold_equality_low_confidence_and_explicit_errors() {
    assert_eq!(route(FIXTURE, 800_000), Selection::Selected(&1));
    assert_eq!(
        route(FIXTURE, 800_001),
        Selection::Fallback(Fallback::LowConfidence)
    );
    let candidates = [("wait", 0), ("east", 1)];
    let menu = LegalMenu::new(&candidates).unwrap();
    for (error, expected) in [
        (AnswerError::Backend, Fallback::Backend),
        (AnswerError::Malformed, Fallback::Malformed),
    ] {
        assert_eq!(
            menu.select_recorded_choice("move", Err(error), threshold(0)),
            Selection::Fallback(expected)
        );
    }
}

#[test]
fn threshold_equality_and_non_argmax_host_choice_are_preserved() {
    let mut v: Value = serde_json::from_slice(FIXTURE).unwrap();
    v["answers"]["move"]["choice"] = json!("wait");
    assert_eq!(
        route(&serde_json::to_vec(&v).unwrap(), 800_000),
        Selection::Selected(&0)
    );
}

#[test]
fn distribution_mismatch_and_backend_failure_never_select() {
    let base: Value = serde_json::from_slice(FIXTURE).unwrap();
    for probabilities in [
        json!({"east":1_000_000}),
        json!({"east":800_000,"wait":200_000,"extra":0}),
        json!({"east":800_000,"other":200_000}),
        json!({"east":799_999,"wait":200_000}),
        json!({"east":800_001,"wait":200_000}),
        json!({"east":1_000_001,"wait":0}),
        json!({"east":-1,"wait":1_000_001}),
        json!({"east":0.8,"wait":0.2}),
        // Already-quantized host recordings require exact sums, not tolerance.
        json!({"east":500_000,"wait":499_999}),
        json!([]),
        Value::Null,
    ] {
        let mut v = base.clone();
        v["answers"]["move"]["probabilities"] = probabilities;
        malformed(v);
    }
    let mut v = base;
    v["answers"]["move"]["choice"] = json!("unoffered");
    assert_eq!(
        route(&serde_json::to_vec(&v).unwrap(), 0),
        Selection::Fallback(Fallback::UnofferedChoice)
    );
}

#[test]
fn confidence_requires_bounded_integer_millionths() {
    for confidence in [
        json!(-1),
        json!(1_000_001),
        json!(0.8),
        json!(800_000.0),
        json!("NaN"),
        Value::Null,
        json!(u64::MAX),
    ] {
        let mut v: Value = serde_json::from_slice(FIXTURE).unwrap();
        v["answers"]["move"]["confidence"] = confidence;
        malformed(v);
    }
    for confidence in [0, 1_000_000] {
        let mut v: Value = serde_json::from_slice(FIXTURE).unwrap();
        v["answers"]["move"]["confidence"] = json!(confidence);
        assert_eq!(
            route(&serde_json::to_vec(&v).unwrap(), confidence),
            Selection::Selected(&1)
        );
    }
}

#[test]
fn duplicate_fields_wrong_question_and_multiple_answers_refuse() {
    let base: Value = serde_json::from_slice(FIXTURE).unwrap();
    for field in ["kind", "choice", "confidence", "probabilities"] {
        let mut v = base.clone();
        v["answers"]["move"].as_object_mut().unwrap().remove(field);
        malformed(v);
    }
    for kind in [json!("score"), json!("noul"), json!("Choice"), Value::Null] {
        let mut v = base.clone();
        v["answers"]["move"]["kind"] = kind;
        malformed(v);
    }
    for answers in [
        json!({}),
        json!({"other":base["answers"]["move"]}),
        json!({"move":base["answers"]["move"], "other":base["answers"]["move"]}),
        Value::Null,
    ] {
        let mut v = base.clone();
        v["answers"] = answers;
        malformed(v);
    }
    for field in ["answers", "usage"] {
        let mut v = base.clone();
        v.as_object_mut().unwrap().remove(field);
        malformed(v);
    }
    for field in ["input_tokens", "cost_microunits"] {
        let mut v = base.clone();
        v["usage"].as_object_mut().unwrap().remove(field);
        malformed(v);
    }
    let raw = std::str::from_utf8(FIXTURE).unwrap();
    // Exercise derived-struct fields as well as custom map-key refusal.
    for field in ["kind", "choice", "probabilities", "confidence"] {
        let value = base["answers"]["move"][field].to_string();
        let duplicate = raw.replace(
            &format!("\"{field}\":{value}"),
            &format!("\"{field}\":{value},\"{field}\":{value}"),
        );
        // probabilities serialization may reorder keys; construct it explicitly.
        let mut fields = base["answers"]["move"].as_object().unwrap().clone();
        fields.remove(field);
        let rest = serde_json::to_string(&fields).unwrap();
        let answer = format!("{{\"{field}\":{value},\"{field}\":{value},{}", &rest[1..]);
        let record = format!(
            r#"{{"answers":{{"move":{answer}}},"usage":{{"input_tokens":0,"cost_microunits":0}}}}"#
        );
        assert_eq!(
            route(record.as_bytes(), 0),
            Selection::Fallback(Fallback::Malformed)
        );
        if duplicate != raw {
            assert_eq!(
                route(duplicate.as_bytes(), 0),
                Selection::Fallback(Fallback::Malformed)
            );
        }
    }
    for record in [
        raw.replace(
            "\"input_tokens\":0",
            "\"input_tokens\":0,\"input_tokens\":0",
        ),
        raw.replace(
            "\"cost_microunits\":0",
            "\"cost_microunits\":0,\"cost_microunits\":0",
        ),
        raw.replace(
            "\"usage\":",
            "\"usage\":{\"input_tokens\":0,\"cost_microunits\":0},\"usage\":",
        ),
        raw.replace("\"answers\":", "\"answers\":{},\"answers\":"),
        raw.replace("\"wait\":200000", "\"wait\":200000,\"wa\\u0069t\":0"),
    ] {
        assert_eq!(
            route(record.as_bytes(), 0),
            Selection::Fallback(Fallback::Malformed)
        );
    }
    let answer = base["answers"]["move"].to_string();
    for bytes in [
        format!(
            r#"{{"answers":{{"move":{answer},"move":{answer}}},"usage":{{"input_tokens":0,"cost_microunits":0}}}}"#
        ),
        raw.replace("\"east\":800000", "\"east\":0,\"east\":800000"),
        raw.replace(
            "\"kind\":\"choice\"",
            "\"kind\":\"score\",\"kind\":\"choice\"",
        ),
        raw.replace("\"east\":800000", "\"east\":NaN"),
        raw.replace("\"east\":800000", "\"east\":1e999"),
        format!("{raw} {{}}"),
        format!("[{},{}]", base["answers"], base["usage"]),
        format!(
            r#"{{"answers":{{"move":["choice","east",{{"east":800000,"wait":200000}},800000]}},"usage":{}}}"#,
            base["usage"]
        ),
        format!(r#"{{"answers":{},"usage":[0,0]}}"#, base["answers"]),
        "null".into(),
        "".into(),
    ] {
        assert_eq!(
            route(bytes.as_bytes(), 0),
            Selection::Fallback(Fallback::Malformed)
        );
    }
}

#[test]
fn oversized_record_and_utf8_label_boundaries_refuse() {
    let label = "🦀".repeat(256); // 1024 bytes
    let candidates = [(label.as_str(), 7), ("e\u{301}", 8)];
    let menu = LegalMenu::new(&candidates).unwrap();
    let recording = json!({"answers":{"move":{"kind":"choice","choice":label,"probabilities":{&label:1_000_000,"e\u{301}":0},"confidence":1_000_000}},"usage":{"input_tokens":0,"cost_microunits":0}});
    assert!(matches!(
        menu.select_recorded_choice(
            "move",
            Ok(&serde_json::to_vec(&recording).unwrap()),
            threshold(0)
        ),
        Selection::Selected(&7)
    ));
    let mut wrong = recording;
    wrong["answers"]["move"]["choice"] = json!("é");
    assert_eq!(
        menu.select_recorded_choice(
            "move",
            Ok(&serde_json::to_vec(&wrong).unwrap()),
            threshold(0)
        ),
        Selection::Fallback(Fallback::UnofferedChoice)
    );
    let too_long = format!("{label}x");
    assert!(matches!(
        LegalMenu::new(&[(too_long.as_str(), 0), ("ok", 1)]),
        Err(MenuError::Label)
    ));
    assert!(matches!(
        LegalMenu::new(&[("", 0), ("ok", 1)]),
        Err(MenuError::Label)
    ));
    assert!(matches!(
        LegalMenu::new(&[("same", 0), ("same", 1)]),
        Err(MenuError::DuplicateLabel)
    ));
}

#[test]
fn maximum_menu_and_question_name_boundaries() {
    let labels: Vec<_> = (0..256).map(|n| format!("option-{n}")).collect();
    let candidates: Vec<_> = labels
        .iter()
        .enumerate()
        .map(|(n, s)| (s.as_str(), n))
        .collect();
    let menu = LegalMenu::new(&candidates[..255]).unwrap();
    let probabilities: serde_json::Map<_, _> = labels[..255]
        .iter()
        .enumerate()
        .map(|(n, s)| (s.clone(), json!(if n == 254 { 1_000_000 } else { 0 })))
        .collect();
    let name = "é".repeat(128);
    let recording = json!({"answers":{&name:{"kind":"choice","choice":labels[254],"probabilities":probabilities,"confidence":1_000_000}},"usage":{"input_tokens":0,"cost_microunits":0}});
    let bytes = serde_json::to_vec(&recording).unwrap();
    assert!(matches!(
        menu.select_recorded_choice(&name, Ok(&bytes), threshold(1_000_000)),
        Selection::Selected(&254)
    ));
    assert!(matches!(LegalMenu::new(&candidates), Err(MenuError::Size)));
    assert!(matches!(
        LegalMenu::new(&candidates[..1]),
        Err(MenuError::Size)
    ));
    for bad in [String::new(), format!("{name}x")] {
        assert_eq!(
            menu.select_recorded_choice(&bad, Ok(&bytes), threshold(0)),
            Selection::Fallback(Fallback::Malformed)
        );
    }
}

#[test]
fn oversized_and_invalid_utf8_recordings_are_refused() {
    assert_eq!(
        route(&vec![b' '; 1_048_577], 0),
        Selection::Fallback(Fallback::Malformed)
    );
    assert_eq!(route(&[255], 0), Selection::Fallback(Fallback::Malformed));
}
