use coglet_surface_rust::decision::{AnswerError, Escalation, Probability, Route};
use coglet_surface_rust::recorded_score::{
    MAX_RECORD_BYTES, RecordedScoreError, decode_recorded_score, route_recorded_score,
};
use coglet_surface_rust::score::{Score, ScoreSelection};
use serde_json::{Value, json};

// Literal bytes match result_json in crates/coglet-llm/src/decide.rs:545-556:
// sorted object keys, integer millionths, zero-based ordinal, no request ID.
const HOST: &[u8] = br#"{"answers":{"risk":{"confidence":800000,"kind":"score","probabilities":{"high":500000,"low":500000},"score":1}},"usage":{"cost_microunits":0,"input_tokens":7}}"#;
fn threshold() -> Probability {
    Probability::new(800_000).unwrap()
}
fn run(bytes: &[u8]) -> Result<Route<ScoreSelection<'static>>, RecordedScoreError> {
    let score = Score::new(&["low", "high"]).unwrap();
    route_recorded_score(Ok(bytes), "risk", &score, threshold())
}
fn malformed(value: Value) {
    assert_eq!(
        run(&serde_json::to_vec(&value).unwrap()),
        Err(RecordedScoreError::Malformed)
    );
}

#[test]
fn host_bytes_two_levels_ties_order_and_input_preservation() {
    let bytes = HOST.to_vec();
    let labels = ["low", "high"];
    let before = labels;
    let score = Score::new(&labels).unwrap();
    let decoded = decode_recorded_score(&bytes, "risk", &score).unwrap();
    assert_eq!(
        decoded.select(&score, threshold()),
        Route::Ready(ScoreSelection {
            label: "high",
            ordinal: 1
        })
    );
    assert_eq!(bytes, HOST);
    assert_eq!(labels, before);
    // Ordinal follows the caller's ORIGINAL request ordering, not sorted keys.
    let reverse = Score::new(&["high", "low"]).unwrap();
    assert_eq!(
        decoded.select(&reverse, threshold()),
        Route::Ready(ScoreSelection {
            label: "low",
            ordinal: 1
        })
    );
}

#[test]
fn score_confidence_and_distribution_mode_are_independent() {
    let mut v: Value = serde_json::from_slice(HOST).unwrap();
    v["answers"]["risk"]["probabilities"] = json!({"low":1_000_000,"high":0});
    assert_eq!(
        run(&serde_json::to_vec(&v).unwrap()).unwrap(),
        Route::Ready(ScoreSelection {
            label: "high",
            ordinal: 1
        })
    );
    v["answers"]["risk"]["confidence"] = json!(799999);
    assert_eq!(
        run(&serde_json::to_vec(&v).unwrap()).unwrap(),
        Route::Escalate(Escalation::LowConfidence)
    );
    v["answers"]["risk"]["probabilities"]["high"] = json!(1);
    malformed(v); // Malformed wins even at low confidence.
}

#[test]
fn full_255_levels_unicode_and_zero_masses() {
    let labels: Vec<_> = (0..255).map(|i| format!("級🦀{i}")).collect();
    let refs: Vec<_> = labels.iter().map(String::as_str).collect();
    let score = Score::new(&refs).unwrap();
    let probs: serde_json::Map<String, Value> = labels
        .iter()
        .enumerate()
        .map(|(i, s)| (s.clone(), json!(if i == 0 { 1_000_000 } else { 0 })))
        .collect();
    let bytes = serde_json::to_vec(&json!({"answers":{"評点":{"kind":"score","score":254,"confidence":1000000,"probabilities":probs}},"usage":{"input_tokens":u64::MAX,"cost_microunits":0}})).unwrap();
    let result = route_recorded_score(Ok(&bytes), "評点", &score, threshold()).unwrap();
    assert_eq!(
        result,
        Route::Ready(ScoreSelection {
            label: &labels[254],
            ordinal: 254
        })
    );
}

#[test]
fn absent_backend_and_low_confidence_are_distinct() {
    let score = Score::new(&["low", "high"]).unwrap();
    assert_eq!(
        route_recorded_score(Err(AnswerError::Backend), "risk", &score, threshold()),
        Err(RecordedScoreError::Backend)
    );
    assert_eq!(
        route_recorded_score(Err(AnswerError::Malformed), "risk", &score, threshold()),
        Err(RecordedScoreError::Malformed)
    );
    assert_eq!(
        route_recorded_score(Ok(HOST), "missing", &score, threshold()),
        Err(RecordedScoreError::MissingQuestion)
    );
    assert_eq!(
        run(br#"{"error":"backend"}"#),
        Err(RecordedScoreError::Malformed)
    );
}

#[test]
fn strict_fields_kinds_and_integer_tokens() {
    let base: Value = serde_json::from_slice(HOST).unwrap();
    for key in ["kind", "score", "probabilities", "confidence"] {
        let mut v = base.clone();
        v["answers"]["risk"].as_object_mut().unwrap().remove(key);
        malformed(v);
    }
    for (field, invalid) in [
        ("kind", json!("choice")),
        ("score", json!(true)),
        ("score", json!(1.0)),
        ("score", json!(-1)),
        ("score", json!(2)),
        ("score", json!(255)),
        ("score", json!(256)),
        ("confidence", json!(1_000_001)),
        ("confidence", json!(800000.0)),
        ("confidence", json!(false)),
        ("probabilities", json!([])),
        ("confidence", Value::Null),
    ] {
        let mut v = base.clone();
        v["answers"]["risk"][field] = invalid;
        malformed(v);
    }
    let mut v = base.clone();
    v["answers"]["risk"]["extra"] = json!(0);
    malformed(v);
    for invalid in [
        json!({"low":1000000}),
        json!({"low":0,"high":0}),
        json!({"low":500000,"other":500000}),
        json!({"low":500000,"high":500001}),
        json!({"low":true,"high":0}),
        json!({"low":1000000.0,"high":0}),
        json!({"low":1000001,"high":0}),
    ] {
        let mut v = base.clone();
        v["answers"]["risk"]["probabilities"] = invalid;
        malformed(v);
    }
    for field in ["input_tokens", "cost_microunits"] {
        let mut v = base.clone();
        v["usage"][field] = json!(-1);
        malformed(v);
        let mut v = base.clone();
        v["usage"].as_object_mut().unwrap().remove(field);
        malformed(v);
    }
    let mut v = base.clone();
    v["extra"] = json!(0);
    malformed(v);
    let mut v = base;
    v["usage"]["extra"] = json!(0);
    malformed(v);
}

#[test]
fn duplicates_trailing_invalid_utf8_nonfinite_and_oversized_refuse() {
    let text = std::str::from_utf8(HOST).unwrap();
    for invalid in [
        text.replace("\"score\":1", "\"score\":0,\"score\":1"),
        text.replace("\"high\":500000", "\"high\":0,\"high\":500000"),
        text.replace("\"usage\":", "\"usage\":{},\"usage\":"),
        text.replace(
            "\"input_tokens\":7",
            "\"input_tokens\":0,\"input_tokens\":7",
        ),
        text.replace("\"risk\":", "\"risk\":{},\"risk\":"),
        text.replace("\"score\":1", "\"score\":1,\"sc\\u006fre\":1"),
        text.replace("800000", "NaN"),
        text.replace("800000", "1e999"),
        text.replace("800000", "Infinity"),
        text.replace("800000", "18446744073709551616"),
        format!("{text} null"),
        format!("{text}{text}"),
    ] {
        assert_eq!(
            run(invalid.as_bytes()),
            Err(RecordedScoreError::Malformed),
            "{invalid}"
        );
    }
    assert_eq!(run(&[255]), Err(RecordedScoreError::Malformed));
    assert_eq!(
        run(&vec![b' '; MAX_RECORD_BYTES + 1]),
        Err(RecordedScoreError::Malformed)
    );
    // Whitespace at the exact byte ceiling is accepted; no canonicalization required.
    let mut exact = HOST.to_vec();
    exact.resize(MAX_RECORD_BYTES, b' ');
    assert!(matches!(run(&exact), Ok(Route::Ready(_))));
}

#[test]
fn bounded_names_objects_labels_and_depth() {
    let base: Value = serde_json::from_slice(HOST).unwrap();
    let mut v = base.clone();
    for i in 0..32 {
        v["answers"][format!("other{i}")] = json!({"kind":"noul","noul":0});
    }
    malformed(v);
    let mut v = base.clone();
    v["answers"]["risk"]["probabilities"] = json!({"x".repeat(1025):1000000,"high":0});
    malformed(v);
    let mut v = base.clone();
    v["answers"]["x".repeat(257)] = json!({});
    malformed(v);
    let mut v = base.clone();
    v["answers"]["other"] = json!({"kind":"noul","noul":0});
    assert!(run(&serde_json::to_vec(&v).unwrap()).is_ok());
    let mut nested = json!(0);
    for _ in 0..10 {
        nested = json!({"n":nested});
    }
    v["answers"]["other"] = nested;
    malformed(v);
    let mut many = serde_json::Map::new();
    for i in 0..256 {
        many.insert(format!("k{i}"), json!(0));
    }
    let mut v = base;
    v["answers"]["other"] = Value::Object(many);
    malformed(v);
    let score = Score::new(&["low", "high"]).unwrap();
    assert_eq!(
        decode_recorded_score(HOST, &"q".repeat(257), &score).unwrap_err(),
        RecordedScoreError::Malformed
    );
}

#[test]
fn public_documented_offline_example() {
    // The same public path as RECORDED_SCORE.md; its literal block is also a doctest.
    assert_eq!(
        run(HOST),
        Ok(Route::Ready(ScoreSelection {
            label: "high",
            ordinal: 1
        }))
    );
}
