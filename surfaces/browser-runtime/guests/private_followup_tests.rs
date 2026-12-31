//! Synthetic private conversation continuity and export isolation.
use super::*;

#[test]
fn private_model_exchange_is_remembered_only_by_its_face() {
    const OTHER: &str = "/user/example/faces/other";
    const TRANSLATION: &str = "Synthetic amber translation";
    let mut f = attached();
    let id = search(&mut f);
    f.hears(
        STORE,
        ANSWER,
        json!({"id":id,"text":"Synthetic violet reference"}),
    );
    f.sent();
    f.owner_asks(2, "Translate an unrelated invented sentence");
    let (model, _) = f.model();
    f.model_says(&model, TRANSLATION);
    f.sent();
    let saved: Value = serde_json::from_slice(&f.files["/data/talk.json"]).unwrap();
    assert!(!saved["past"].to_string().contains(TRANSLATION));
    assert!(saved["store_past"].to_string().contains(TRANSLATION));
    f.owner_asks(3, "Make it shorter");
    let (model, prompt) = f.model();
    assert!(prompt.contains(TRANSLATION));
    assert!(prompt.contains("Translate an unrelated invented sentence"));
    f.put("/data/settings.json", &json!({"memory_paused":true}));
    f.model_says(&model, "Short synthetic amber");
    f.sent();
    let paused: Value = serde_json::from_slice(&f.files["/data/talk.json"]).unwrap();
    assert_eq!(paused["store_past"], saved["store_past"]);
    f.hears(
        OTHER,
        "cogent.ask",
        json!({"number":1,"ask":{"text":"Hello"}}),
    );
    let (_, prompt) = f.model();
    assert!(!prompt.contains(TRANSLATION));
    f.hears(
        OTHER,
        "cogent.ask",
        json!({"number":2,"catch_up":{"told":[]}}),
    );
    assert!(!f.sent()[0].3.to_string().contains(TRANSLATION));
}
