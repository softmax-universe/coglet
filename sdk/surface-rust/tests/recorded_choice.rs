use coglet_surface_rust::decision::{
    AnswerError, Escalation, LegalMenu, MenuError, Probability, Route,
};
use coglet_surface_rust::recorded_choice::RecordedChoiceMenu;
use serde_json::{Value, json};

const FIXTURE: &[u8] = include_bytes!("fixtures/recorded_choice.json");
fn threshold(n: u32) -> Probability {
    Probability::new(n).unwrap()
}
fn route(bytes: &[u8], n: u32) -> Route<&'static u8> {
    static CANDIDATES: [(&str, u8); 2] = [("wait", 0), ("east", 1)];
    LegalMenu::new(&CANDIDATES)
        .unwrap()
        .select_recorded_choice("move", Ok(bytes), threshold(n))
}
fn malformed(v: Value) {
    assert_eq!(
        route(&serde_json::to_vec(&v).unwrap(), 0),
        Route::Escalate(Escalation::Malformed)
    );
}

#[test]
fn host_recording_selects_original_nonclone_candidate_and_replays_unchanged() {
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
            Route::Ready(candidate) => assert!(std::ptr::eq(candidate, &candidates[1].1)),
            Route::Escalate(reason) => panic!("unexpected {reason:?}"),
        }
    }
    assert_eq!(bytes, before);
    assert_eq!(candidates[0].1.0, "hold");
    assert_eq!(candidates[1].1.0, "step");
}

#[test]
fn threshold_equality_low_confidence_and_explicit_errors() {
    assert_eq!(route(FIXTURE, 800_000), Route::Ready(&1));
    assert_eq!(
        route(FIXTURE, 800_001),
        Route::Escalate(Escalation::LowConfidence)
    );
    let candidates = [("wait", 0), ("east", 1)];
    let menu = LegalMenu::new(&candidates).unwrap();
    for (error, expected) in [
        (AnswerError::Backend, Escalation::Backend),
        (AnswerError::Malformed, Escalation::Malformed),
    ] {
        assert_eq!(
            menu.select_recorded_choice("move", Err(error), threshold(0)),
            Route::Escalate(expected)
        );
    }
}

#[test]
fn host_semantics_do_not_require_argmax_or_confidence_to_equal_mass() {
    let mut v: Value = serde_json::from_slice(FIXTURE).unwrap();
    v["answers"]["move"]["choice"] = json!("wait");
    assert_eq!(
        route(&serde_json::to_vec(&v).unwrap(), 800_000),
        Route::Ready(&0)
    );
}

#[test]
fn complete_exact_menu_distribution_required() {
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
        Route::Escalate(Escalation::UnofferedChoice)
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
            Route::Ready(&1)
        );
    }
}

#[test]
fn wrong_missing_extra_and_duplicate_answers_or_fields_refused() {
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
        "null".into(),
        "".into(),
    ] {
        assert_eq!(
            route(bytes.as_bytes(), 0),
            Route::Escalate(Escalation::Malformed)
        );
    }
}

#[test]
fn labels_are_exact_utf8_bytes_not_normalized_and_have_host_limits() {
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
        Route::Ready(&7)
    ));
    let mut wrong = recording;
    wrong["answers"]["move"]["choice"] = json!("é");
    assert_eq!(
        menu.select_recorded_choice(
            "move",
            Ok(&serde_json::to_vec(&wrong).unwrap()),
            threshold(0)
        ),
        Route::Escalate(Escalation::UnofferedChoice)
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
        Route::Ready(&254)
    ));
    assert!(matches!(LegalMenu::new(&candidates), Err(MenuError::Size)));
    assert!(matches!(
        LegalMenu::new(&candidates[..1]),
        Err(MenuError::Size)
    ));
    for bad in [String::new(), format!("{name}x")] {
        assert_eq!(
            menu.select_recorded_choice(&bad, Ok(&bytes), threshold(0)),
            Route::Escalate(Escalation::Malformed)
        );
    }
}

#[test]
fn oversized_and_invalid_utf8_recordings_are_refused() {
    assert_eq!(
        route(&vec![b' '; 1_048_577], 0),
        Route::Escalate(Escalation::Malformed)
    );
    assert_eq!(route(&[255], 0), Route::Escalate(Escalation::Malformed));
}
