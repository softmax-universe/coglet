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
