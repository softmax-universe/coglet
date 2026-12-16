use coglet_guest_rust::{
    decision::{AnswerError, Probability},
    recorded_score::*,
    score::{OrderedScore, ScoreFallback, ScoreRoute},
    weighted_score::{Direction, Error, Term},
};
use serde_json::{Value, json};
const HOST: &[u8] = include_bytes!("../examples/fixtures/recorded_score.json");
fn p(n: u32) -> Probability {
    Probability::new(n).unwrap()
}
fn record(ordinal: u8) -> Vec<u8> {
    let mut v: Value = serde_json::from_slice(HOST).unwrap();
    v["answers"]["risk"]["score"] = json!(ordinal);
    serde_json::to_vec(&v).unwrap()
}
fn term<'a>(scale: &'a OrderedScore<'a, ()>) -> Term<'a, ()> {
    Term {
        name: "risk",
        scale,
        weight: 1,
        direction: Direction::Higher,
        threshold: p(800_000),
    }
}
#[test]
fn recorded_score_legal_selection() {
    let levels = [("low", ()), ("high", ())];
    let scale = OrderedScore::new(&levels).unwrap();
    let options = [
        ("hold", String::from("hold action")),
        ("notify", String::from("notify action")),
    ];
    let low = record(0);
    let records = [
        CandidateRecord {
            candidate: "notify",
            result: Ok(HOST),
        },
        CandidateRecord {
            candidate: "hold",
            result: Ok(&low),
        },
    ];
    match select_recorded_candidates(&options, &[term(&scale)], &records).unwrap() {
        Selection::Selected { value, score } => {
            assert!(std::ptr::eq(value, &options[1].1));
            assert_eq!(score.millionths_floor(), 1_000_000);
        }
        Selection::Abstain => panic!("not tied"),
    }
    let menu = OrderedScore::new(&options).unwrap();
    // Wrong labels cannot be smuggled into a legal menu.
    assert_eq!(
        decode_recorded_score(HOST, "risk", &menu).unwrap_err(),
        RecordedScoreError::Malformed
    );
}
#[test]
fn threshold_equality() {
    let levels = [("low", 0), ("high", 1)];
    let scale = OrderedScore::new(&levels).unwrap();
    assert!(matches!(
        route_recorded_score(Ok(HOST), "risk", &scale, p(800_000)),
        Ok(ScoreRoute::Selected(_))
    ));
    assert_eq!(
        route_recorded_score(Ok(HOST), "risk", &scale, p(800_001)),
        Ok(ScoreRoute::Fallback(ScoreFallback::LowConfidence))
    );
    assert_eq!(
        route_recorded_score(Err(AnswerError::Backend), "risk", &scale, p(0)),
        Err(RecordedScoreError::Backend)
    );
    assert_eq!(
        route_recorded_score(Ok(HOST), "absent", &scale, p(0)),
        Err(RecordedScoreError::MissingQuestion)
    );
    assert!(Probability::new(1_000_001).is_err());
}
#[test]
fn candidate_mismatch_refuses() {
    let levels = [("low", ()), ("high", ())];
    let scale = OrderedScore::new(&levels).unwrap();
    let options = [("a", ()), ("b", ())];
    for names in [
        vec!["a"],
        vec!["a", "a"],
        vec!["a", "c"],
        vec!["a", "b", "c"],
    ] {
        let records: Vec<_> = names
            .iter()
            .map(|name| CandidateRecord {
                candidate: name,
                result: Ok(HOST),
            })
            .collect();
        assert_eq!(
            select_recorded_candidates(&options, &[term(&scale)], &records),
            Err(RecordedScoreError::CandidateMismatch)
        );
    }
    let decoded = decode_recorded_score(HOST, "risk", &scale).unwrap();
    let reversed = [("high", ()), ("low", ())];
    assert_eq!(
        decoded.select(&OrderedScore::new(&reversed).unwrap(), p(0)),
        ScoreRoute::Fallback(ScoreFallback::Malformed)
    );
}
#[test]
fn malformed_nonfinite_scores() {
    let levels = [("low", ()), ("high", ())];
    let scale = OrderedScore::new(&levels).unwrap();
    let text = std::str::from_utf8(HOST).unwrap();
    for token in [
        "NaN",
        "Infinity",
        "1e999",
        "1.0",
        "-1",
        "true",
        "null",
        "18446744073709551616",
        "2",
    ] {
        let bytes = text.replace("\"score\":1", &format!("\"score\":{token}"));
        assert_eq!(
            decode_recorded_score(bytes.as_bytes(), "risk", &scale).unwrap_err(),
            RecordedScoreError::Malformed,
            "{token}"
        );
    }
    for invalid in [
        text.replace("\"score\":1", "\"score\":0,\"sc\\u006fre\":1"),
        format!("{text} null"),
        text.replace("800000", "1000001"),
        text.replace("500000", "499999"),
        text.replace("\"kind\":\"score\"", "\"kind\":\"noul\""),
    ] {
        assert_eq!(
            decode_recorded_score(invalid.as_bytes(), "risk", &scale).unwrap_err(),
            RecordedScoreError::Malformed
        );
    }
    // A malformed losing candidate refuses the entire selection, even at zero weight.
    let low = record(0);
    let bad = text.replace("800000", "NaN");
    let options = [("winner", ()), ("loser", ())];
    let records = [
        CandidateRecord {
            candidate: "winner",
            result: Ok(HOST),
        },
        CandidateRecord {
            candidate: "loser",
            result: Ok(bad.as_bytes()),
        },
    ];
    assert!(select_recorded_candidates(&options, &[term(&scale)], &records).is_err());
    let mut low_conf: Value = serde_json::from_slice(&low).unwrap();
    low_conf["answers"]["risk"]["confidence"] = json!(799999);
    let low_conf = serde_json::to_vec(&low_conf).unwrap();
    let records = [
        CandidateRecord {
            candidate: "winner",
            result: Ok(HOST),
        },
        CandidateRecord {
            candidate: "loser",
            result: Ok(&low_conf),
        },
    ];
    assert_eq!(
        select_recorded_candidates(&options, &[term(&scale)], &records),
        Err(RecordedScoreError::Policy(Error::Refused(
            ScoreFallback::LowConfidence
        )))
    );
}
#[test]
fn exact_over_limits() {
    let levels = [("low", ()), ("high", ())];
    let scale = OrderedScore::new(&levels).unwrap();
    let mut exact = HOST.to_vec();
    exact.resize(MAX_RECORD_BYTES, b' ');
    assert!(decode_recorded_score(&exact, "risk", &scale).is_ok());
    exact.push(b' ');
    assert_eq!(
        decode_recorded_score(&exact, "risk", &scale).unwrap_err(),
        RecordedScoreError::Malformed
    );
    for count in [255, 256] {
        let labels: Vec<_> = (0..count).map(|i| format!("l{i}")).collect();
        let levels: Vec<_> = labels.iter().map(|s| (s.as_str(), ())).collect();
        let built = OrderedScore::new(&levels);
        if count == 256 {
            assert!(built.is_err());
            continue;
        }
        let probabilities: serde_json::Map<_, _> = labels
            .iter()
            .enumerate()
            .map(|(i, s)| (s.clone(), json!(if i == 0 { 1_000_000 } else { 0 })))
            .collect();
        let bytes = serde_json::to_vec(&json!({"answers":{"risk":{"kind":"score","score":254,"confidence":1_000_000,"probabilities":probabilities}},"usage":{"input_tokens":u64::MAX,"cost_microunits":0}})).unwrap();
        assert!(decode_recorded_score(&bytes, "risk", &built.unwrap()).is_ok());
    }
    for len in [1024, 1025] {
        let name = "x".repeat(len);
        assert_eq!(
            OrderedScore::new(&[(name.as_str(), ()), ("high", ())]).is_ok(),
            len == 1024
        );
    }
    for count in [32, 33] {
        let mut v: Value = serde_json::from_slice(HOST).unwrap();
        for i in 1..count {
            v["answers"][format!("q{i}")] = json!({});
        }
        assert_eq!(
            decode_recorded_score(&serde_json::to_vec(&v).unwrap(), "risk", &scale).is_ok(),
            count == 32
        );
    }
}
#[test]
fn deterministic_ties() {
    let levels = [("low", ()), ("high", ())];
    let scale = OrderedScore::new(&levels).unwrap();
    for options in [[("a", 1), ("b", 2)], [("b", 2), ("a", 1)]] {
        let records = [
            CandidateRecord {
                candidate: "a",
                result: Ok(HOST),
            },
            CandidateRecord {
                candidate: "b",
                result: Ok(HOST),
            },
        ];
        assert_eq!(
            select_recorded_candidates(&options, &[term(&scale)], &records),
            Ok(Selection::Abstain)
        );
    }
    // Distribution ties never replace the host's ordinal.
    assert!(
        matches!(scale.select(Ok(coglet_guest_rust::score::ScoreAnswer { ordinal: 1, probabilities: &[("low",500000),("high",500000)], confidence:800000 }),p(800000)),ScoreRoute::Selected(s) if s.ordinal==1)
    );
}
#[test]
fn unchanged_inputs() {
    let bytes = HOST.to_vec();
    let before = bytes.clone();
    let levels = [
        ("low", String::from("safe")),
        ("high", String::from("candidate")),
    ];
    let original = levels.clone();
    let scale = OrderedScore::new(&levels).unwrap();
    let decoded = decode_recorded_score(&bytes, "risk", &scale).unwrap();
    assert!(
        matches!(decoded.select(&scale,p(800000)),ScoreRoute::Selected(s) if std::ptr::eq(s.value,&levels[1].1))
    );
    assert_eq!(bytes, before);
    assert_eq!(levels, original);
}
