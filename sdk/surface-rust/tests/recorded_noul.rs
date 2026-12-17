use coglet_surface_rust::decision::{AnswerError, Probability};
use coglet_surface_rust::noul_screen::Screen;
use coglet_surface_rust::recorded_noul::{
    MAX_ANSWERS, MAX_RECORD_BYTES, decode_noul, screen_recorded_noul,
};
use serde_json::json;

// Exact result_json shape from crates/coglet-llm/src/decide.rs:545–556.
// No invented request ID, success wrapper, floating probabilities or confidence.
fn host_bytes(noul: u32) -> Vec<u8> {
    json!({"answers":{"screen":{"kind":"noul","noul":noul}},
           "usage":{"input_tokens":12,"cost_microunits":0}})
    .to_string()
    .into_bytes()
}

fn threshold(n: u32) -> Probability {
    Probability::new(n).unwrap()
}

fn refuse(bytes: &[u8]) {
    assert_eq!(
        decode_noul(Ok(bytes), "screen"),
        Err(AnswerError::Malformed)
    );
    assert_eq!(
        screen_recorded_noul(Ok(bytes), "screen", threshold(0)),
        Screen::Fallback(AnswerError::Malformed)
    );
}

#[test]
fn host_serializer_bytes_round_trip_without_mutation() {
    let bytes = host_bytes(800_000);
    assert_eq!(bytes, br#"{"answers":{"screen":{"kind":"noul","noul":800000}},"usage":{"cost_microunits":0,"input_tokens":12}}"#);
    let before = bytes.clone();
    let name = String::from("screen");
    let result = decode_noul(Ok(&bytes), &name).unwrap();
    assert_eq!(result.p_true(), 800_000);
    assert!(std::ptr::eq(
        result.original_bytes().as_ptr(),
        bytes.as_ptr()
    ));
    assert_eq!(result.original_bytes(), before);
    assert_eq!(name, "screen");
    assert_eq!(
        result.screen(threshold(800_000)),
        Screen::Proceed { p_true: 800_000 }
    );
    assert_eq!(decode_noul(Ok(&bytes), &name).unwrap(), result);
}

#[test]
fn existing_raw_probability_policy_inclusive_not_certainty() {
    for (p, t, expected) in [
        (0, 0, Screen::Proceed { p_true: 0 }),
        (1_000_000, 1_000_000, Screen::Proceed { p_true: 1_000_000 }),
        (500_000, 500_000, Screen::Proceed { p_true: 500_000 }),
        (799_999, 800_000, Screen::Skip { p_true: 799_999 }),
        (100_000, 800_000, Screen::Skip { p_true: 100_000 }),
    ] {
        assert_eq!(
            screen_recorded_noul(Ok(&host_bytes(p)), "screen", threshold(t)),
            expected
        );
    }
}

#[test]
fn selected_question_missing_wrong_kind_and_backend_refuse() {
    let bytes = host_bytes(900_000);
    for question in ["", "absent", &"a".repeat(257)] {
        assert_eq!(
            decode_noul(Ok(&bytes), question),
            Err(AnswerError::Malformed)
        );
    }
    for error in [AnswerError::Backend, AnswerError::Malformed] {
        assert_eq!(decode_noul(Err(error), "screen"), Err(error));
        assert_eq!(
            screen_recorded_noul(Err(error), "screen", threshold(0)),
            Screen::Fallback(error)
        );
    }
    refuse(br#"{"answers":{"screen":{"kind":"choice","choice":"a","confidence":1000000,"probabilities":{"a":1000000,"b":0}}},"usage":{"input_tokens":0,"cost_microunits":0}}"#);
    refuse(br#"{"error":"backend failed"}"#);
}

#[test]
fn all_selected_fields_closed_unique_and_required() {
    for answer in [
        r#"{}"#,
        r#"{"kind":"noul"}"#,
        r#"{"noul":1}"#,
        r#"{"kind":"box","noul":1}"#,
        r#"{"kind":"noul","noul":1,"confidence":1}"#,
        r#"{"kind":"noul","kind":"noul","noul":1}"#,
        r#"{"kind":"noul","noul":1,"noul":2}"#,
        r#"{"kind":"noul","noul":1,"no\u0075l":2}"#,
        r#"{"kind":false,"noul":1}"#,
        r#"[]"#,
        r#"null"#,
    ] {
        refuse(format!(r#"{{"answers":{{"screen":{answer}}},"usage":{{"input_tokens":0,"cost_microunits":0}}}}"#).as_bytes());
    }
}

#[test]
fn integer_domains_never_coerce() {
    for value in [
        "true",
        "false",
        "null",
        "\"800000\"",
        "800000.0",
        "8e5",
        "-1",
        "-0",
        "1000001",
        "4294967296",
        "NaN",
        "Infinity",
        "1e999",
    ] {
        refuse(
            String::from_utf8(host_bytes(800_000))
                .unwrap()
                .replace("800000", value)
                .as_bytes(),
        );
    }
    for value in ["true", "1.0", "-1", "18446744073709551616", "1e999", "null"] {
        for field in ["input_tokens", "cost_microunits"] {
            let bytes = String::from_utf8(host_bytes(1)).unwrap();
            let old = if field == "input_tokens" {
                "\"input_tokens\":12"
            } else {
                "\"cost_microunits\":0"
            };
            refuse(
                bytes
                    .replace(old, &format!("\"{field}\":{value}"))
                    .as_bytes(),
            );
        }
    }
    let bytes = String::from_utf8(host_bytes(1)).unwrap().replace(
        "\"input_tokens\":12",
        "\"input_tokens\":18446744073709551615",
    );
    assert!(decode_noul(Ok(bytes.as_bytes()), "screen").is_ok());
}

#[test]
fn entire_record_validated_no_partial_selected_result() {
    let good = String::from_utf8(host_bytes(900_000)).unwrap();
    for bytes in [
        good.replace("\"usage\":", "\"extra\":0,\"usage\":"),
        good.replace("\"usage\":", "\"answers\":{},\"usage\":"),
        good.replace(
            "\"input_tokens\":12",
            "\"input_tokens\":12,\"input_tokens\":0",
        ),
        good.replace("\"cost_microunits\":0,", ""),
        good.replace(
            "\"screen\":",
            "\"screen\":{\"kind\":\"noul\",\"noul\":1},\"screen\":",
        ),
        good.replace(
            "\"screen\":",
            "\"other\":{\"kind\":\"noul\",\"noul\":1000001},\"screen\":",
        ),
        good.replace(
            "\"screen\":",
            "\"other\":{\"kind\":\"noul\",\"noul\":1,\"x\":0},\"screen\":",
        ),
        format!("{good}{{}}"),
        format!("{good}garbage"),
    ] {
        refuse(bytes.as_bytes());
    }
    refuse(br#"{"answers":{},"usage":{"input_tokens":0,"cost_microunits":0}}"#);
    let mut invalid_utf8 = host_bytes(1);
    invalid_utf8.push(255);
    refuse(&invalid_utf8);
    let whitespace = format!(" \n{good}\t\r\n");
    assert!(decode_noul(Ok(whitespace.as_bytes()), "screen").is_ok());
}

#[test]
fn mixed_host_answers_preserve_selection() {
    let bytes = json!({"answers":{
        "choice":{"kind":"choice","choice":"a","confidence":900000,"probabilities":{"a":900000,"b":100000}},
        "score":{"kind":"score","score":1,"confidence":900000,"probabilities":{"low":100000,"high":900000}},
        "screen":{"kind":"noul","noul":100000}},
        "usage":{"input_tokens":12,"cost_microunits":0}}).to_string().into_bytes();
    assert_eq!(decode_noul(Ok(&bytes), "screen").unwrap().p_true(), 100_000);
    for (from, to) in [
        ("\"confidence\":900000", "\"confidence\":1000001"),
        ("\"score\":1", "\"score\":2"),
        ("\"choice\":\"a\"", "\"choice\":\"absent\""),
    ] {
        refuse(
            String::from_utf8(bytes.clone())
                .unwrap()
                .replace(from, to)
                .as_bytes(),
        );
    }
}

#[test]
fn bounded_bytes_objects_names_and_labels() {
    let mut bytes = host_bytes(1);
    bytes.resize(MAX_RECORD_BYTES, b' ');
    assert!(decode_noul(Ok(&bytes), "screen").is_ok());
    bytes.push(b' ');
    refuse(&bytes);
    for name in ["é".repeat(128), "a".repeat(256)] {
        let bytes = String::from_utf8(host_bytes(1))
            .unwrap()
            .replace("screen", &name);
        assert!(decode_noul(Ok(bytes.as_bytes()), &name).is_ok());
    }
    for name in [String::new(), "a".repeat(257), "é".repeat(129)] {
        refuse(
            String::from_utf8(host_bytes(1))
                .unwrap()
                .replace("screen", &name)
                .as_bytes(),
        );
    }
    let mut answers = serde_json::Map::new();
    for i in 0..MAX_ANSWERS {
        answers.insert(format!("q{i}"), json!({"kind":"noul","noul":1}));
    }
    let bytes =
        json!({"answers":answers,"usage":{"input_tokens":0,"cost_microunits":0}}).to_string();
    assert!(decode_noul(Ok(bytes.as_bytes()), "q0").is_ok());
    answers.insert("screen".into(), json!({"kind":"noul","noul":1}));
    refuse(
        json!({"answers":answers,"usage":{"input_tokens":0,"cost_microunits":0}})
            .to_string()
            .as_bytes(),
    );
    refuse(format!("{}0{}", "{".repeat(68), "}".repeat(68)).as_bytes());
    refuse(format!("[{}]", "0,".repeat(10000)).as_bytes());
    // Preflight rejects huge raw string tokens before allocating decoded strings.
    refuse(format!(r#"{{"{}":0}}"#, "a".repeat(6145)).as_bytes());
}

#[test]
fn escaped_equivalent_question_duplicates_and_long_option_labels_refuse() {
    refuse(br#"{"answers":{"screen":{"kind":"noul","noul":1},"scr\u0065en":{"kind":"noul","noul":2}},"usage":{"input_tokens":0,"cost_microunits":0}}"#);
    let label = "a".repeat(1024);
    let bytes = json!({"answers":{"screen":{"kind":"noul","noul":1},
        "other":{"kind":"choice","choice":label,"confidence":1,"probabilities":{label.clone():1,"b":999999}}},
        "usage":{"input_tokens":0,"cost_microunits":0}}).to_string();
    assert!(decode_noul(Ok(bytes.as_bytes()), "screen").is_ok());
    refuse(bytes.replace(&label, &"a".repeat(1025)).as_bytes());
}

#[test]
fn public_documented_example_is_exercised() {
    // The doc is compiled verbatim as recorded_noul module doctests too.
    assert!(include_str!("../RECORDED_NOUL.md").contains("screen_recorded_noul"));
    let bytes = br#"{"answers":{"worth_calling":{"kind":"noul","noul":800000}},"usage":{"cost_microunits":0,"input_tokens":12}}"#;
    assert_eq!(
        screen_recorded_noul(Ok(bytes), "worth_calling", threshold(800_000)),
        Screen::Proceed { p_true: 800_000 }
    );
}
