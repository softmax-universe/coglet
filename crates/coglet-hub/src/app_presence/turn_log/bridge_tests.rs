//! What the log keeps of an App Bridge's steps.
use super::{tests::logged, *};

#[test]
fn only_marked_bridge_steps_are_private() {
    for (step, private) in [
        (json!({"tool":"antigravity.list","bridge":true}), true),
        (json!({"tool":"antigravity.list"}), false),
        (json!({"tool":"read_skill"}), false),
        (json!({"tool":"world.inspect","result":{}}), false),
    ] {
        assert_eq!(reads_private(&step), private, "{step}");
    }
}

#[test]
fn a_bridges_words_stay_out_also_as_an_error() {
    let lines = logged(|logs| {
        let log = logs.begin("t");
        for error in [
            json!("Could not open the clinic notes"),
            json!("clinic"),
            json!({"file": "clinic"}),
            json!("deadline_exceeded"),
        ] {
            log.step(
                "tool",
                json!({"tool":"editor.open","bridge":true,"args":{"error":"clinic"},
                    "result":{"error":error}}),
            );
        }
    });
    assert!(!lines[0].to_string().contains("clinic"), "{}", lines[0]);
    assert_eq!(
        lines[0]["steps"][3]["result"],
        json!({"error":"deadline_exceeded"})
    );
}
