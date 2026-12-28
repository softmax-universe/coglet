//! Fixed outcome metadata reaches the model without trusting page text.
use coglet_llm::computer::browser::Session;
use serde_json::{Value, json};

fn page() -> Value {
    json!({"tab_id":7,"nav_seq":3,"url":"https://example.com/","title":"Page",
        "truncated":false,"nodes":[]})
}

#[test]
fn batch_reasons_reach_the_model() {
    let mut session = Session::new(std::time::SystemTime::UNIX_EPOCH);
    for reason in [
        "conflict",
        "permission_denied",
        "invalid_argument",
        "not_found",
        "deadline_exceeded",
        "unsupported",
        "unavailable",
        "internal",
        "future_code",
    ] {
        let out = session.result(
            "browser.batch",
            &json!({"completed":1,"stop":"error",
            "reason":reason,"snapshot":page()}),
        );
        assert_eq!(out["reason"], reason);
        assert_eq!(out["completed_steps"], 1);
        assert_eq!(out["stopped_because"], "error");
    }
    let out = session.result(
        "browser.batch",
        &json!({"completed":1,"stop":"error","snapshot":page()}),
    );
    assert!(out.get("reason").is_none());
}

#[test]
fn unsafe_reason_text_is_not_model_metadata() {
    for capability in ["browser.batch", "browser.edit"] {
        for reason in [
            "",
            "PAGE_TEXT",
            "page text",
            "not-found",
            "é",
            &"x".repeat(65),
        ] {
            let out = Session::new(std::time::SystemTime::UNIX_EPOCH).result(
                capability,
                &json!({"completed":0,
                "stop":"error","reason":reason,"snapshot":page()}),
            );
            assert_eq!(out["reason"], "unknown");
        }
        let out = Session::new(std::time::SystemTime::UNIX_EPOCH).result(
            capability,
            &json!({"completed":0,
            "stop":"error","reason":"x".repeat(64),"snapshot":page()}),
        );
        assert_eq!(out["reason"], "x".repeat(64));
    }
}

#[test]
fn a_hiding_miss_is_not_success_even_when_other_rules_changed_parts() {
    let out = Session::new(std::time::SystemTime::UNIX_EPOCH).result(
        "browser.edit",
        &json!({"completed":2,"changed":3,
        "undoable":2,"stop":"done","reason":"hiding_rule_matched_nothing","snapshot":page()}),
    );
    assert_eq!(out["reason"], "hiding_rule_matched_nothing");
    assert_eq!(out["stopped_because"], "done");
    assert_eq!(out["changed"], 3);
    let note = out["note"].as_str().unwrap();
    assert!(note.contains("still there") && note.contains("right part"));
}
