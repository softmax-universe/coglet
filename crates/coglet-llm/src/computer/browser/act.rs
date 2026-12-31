//! The steps of `chrome_act`.
use serde_json::{Map, Value, json};

pub fn step_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "kind": {"type": "string", "enum": ["click", "hover", "check", "type", "select", "scroll", "press_key", "wait_for", "dismiss_banner", "hide"]},
            "ref": {"type": "string", "description": "Control ref such as e12. For click, hover, check, type and select; optional for scroll and hide. dismiss_banner takes none: to close one certain panel, click its own button."},
            "text": {"type": "string", "description": "Text for type (replaces what the field or editor holds), or text to wait for."},
            "option": {"type": "string", "description": "Option value for select."},
            "report": {"type": "boolean", "description": "For hide without a ref: report newly hidden ad boxes and their clipped viewport rectangles."},
            "dy_px": {"type": "integer", "description": "Pixels for scroll; positive is down."},
            "key": {"type": "string", "enum": ["Tab", "Escape", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Enter", "Return", "Space"], "description": "Tab, Escape or an arrow key such as ArrowDown. Also Enter, right after typing in a search box."},
            "timeout_ms": {"type": "integer", "description": "For wait_for, 0 to 10000. All waits in one call must total under 20000."}
        },
        "required": ["kind"],
        "additionalProperties": false
    })
}

/// The extension refuses the whole call for a ref that a step has no use for.
pub fn request(args: &mut Map<String, Value>) {
    let steps = args.get_mut("steps").and_then(Value::as_array_mut);
    for step in steps.into_iter().flatten() {
        if step["kind"] == "dismiss_banner"
            && let Some(step) = step.as_object_mut()
        {
            step.remove("ref");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::step_schema;
    use serde_json::json;

    #[test]
    fn press_key_schema_constrains_supported_keys() {
        let schema = step_schema();
        assert_eq!(
            schema["properties"]["key"]["enum"],
            json!([
                "Tab",
                "Escape",
                "ArrowUp",
                "ArrowDown",
                "ArrowLeft",
                "ArrowRight",
                "Enter",
                "Return",
                "Space"
            ])
        );
    }
}
