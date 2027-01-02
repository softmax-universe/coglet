//! What the log keeps of an App Bridge's steps.
use super::{tests::logged, *};

/// A bridge's words can be anywhere, also as the names of fields, and the model can
/// repeat them in any later step.
#[test]
fn a_bridges_words_stay_out_wherever_they_are() {
    use coglet_llm::computer::bridges::{answered, failed};
    // Only the planner's mark makes a step a bridge's.
    assert!(reads_private(&json!({"tool":"editor.open","bridge":true})));
    for tool in ["editor.open", "read_skill"] {
        assert!(!reads_private(&json!({"tool":tool})), "{tool}");
    }
    let lines = logged(|logs| {
        let log = logs.begin("t");
        for result in [
            answered(json!({"error": "clinic"})),
            answered(json!({"clinic notes": "text"})),
            answered(json!([{"error": {"clinic": 1}}])),
            failed("deadline_exceeded"),
        ] {
            log.step(
                "tool",
                json!({"tool":"editor.open","bridge":true,"args":{"error":"clinic"},
                    "result":result}),
            );
        }
        log.step(
            "tool",
            json!({"tool":"reminders.set","args":{"clinic":1},
                "result":{"clinic":{"error":"clinic"}}}),
        );
        log.step("model", json!({"text":"clinic"}));
        log.set("reply", json!("clinic"));
    });
    assert!(!lines[0].to_string().contains("clinic"), "{}", lines[0]);
    assert_eq!(
        lines[0]["steps"][3]["result"],
        json!({"error":"deadline_exceeded"})
    );
}
