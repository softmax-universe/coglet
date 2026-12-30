use coglet_llm::computer::{CAPABILITIES, browser, private};
use serde_json::json;

#[test]
fn whiteboard_catalog_and_annotation_results_keep_existing_read_fences() {
    for name in ["display.draw", "display.read_whiteboard"] {
        assert!(CAPABILITIES.contains(&name));
        assert!(!browser::allowed_after_page(name));
        assert!(!private::allowed_after(name));
    }
    assert!(private::read(
        "display.read_whiteboard",
        &json!({"untrusted_snapshot":{"elements":[]}})
    ));
    assert!(!private::read(
        "display.read_whiteboard",
        &json!({"error":"Denied"})
    ));
    // Annotation reads do not grant any new mutation or network authority.
    assert!(!private::allowed_after("display.draw"));
    assert!(!private::allowed_after("web.fetch"));
}
