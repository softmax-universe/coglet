//! The optional hide report is advertised without changing legacy hide calls.
use coglet_llm::computer::browser;
use serde_json::json;

#[test]
fn hide_report_is_an_optional_boolean_in_the_act_schema() {
    let (_, _, schema) = browser::tool("browser.batch").unwrap();
    let step = &schema["properties"]["steps"]["items"];
    assert_eq!(step["properties"]["report"]["type"], "boolean");
    assert_eq!(step["required"], json!(["kind"]));
    assert_eq!(step["additionalProperties"], false);
}

#[test]
fn hide_report_and_legacy_steps_reach_the_adapter_unchanged() {
    let mut session = browser::Session::new(std::time::SystemTime::UNIX_EPOCH);
    session.result(
        "browser.use_open_tab",
        &json!({"tab_id":7,"nav_seq":3,"url":"https://example.org/","nodes":[]}),
    );
    session.begin_reply();
    for step in [
        json!({"kind":"hide","report":true}),
        json!({"kind":"hide","report":false}),
        json!({"kind":"hide"}),
        json!({"kind":"hide","ref":"e1"}),
    ] {
        let request = session
            .request("browser.batch", json!({"tab_id":7,"steps":[step.clone()]}))
            .unwrap();
        assert_eq!(request["steps"], json!([step]));
        assert_eq!(request["nav_seq"], 3);
    }
}
