//! What leaves the screen: Chrome's print window, and the computer's voice.
use serde_json::{Value, json};

/// Added when the app offers both.
pub const INSTRUCTIONS: &str = r#"
- To print a page or save it as a PDF, use chrome_print. "Read this to me" means chrome_aloud. Never say that something was printed."#;

pub(super) fn tool(capability: &str) -> Option<(&'static str, &'static str, Value, Value)> {
    Some(match capability {
        "browser.print" => (
            "chrome_print",
            "Open Chrome's print window for this page after you have answered. The person prints there, or saves a PDF. One page for each request.",
            json!({"tab_id": {"type": "integer"}}),
            json!(["tab_id"]),
        ),
        "browser.aloud" => (
            "chrome_aloud",
            "Read text to the person with the computer's voice. It goes on after you have answered.",
            json!({
                "action": {"type": "string", "enum": ["speak", "pause", "resume", "stop"]},
                "tab_id": {"type": "integer", "description": "For speak: read this page's article. Do not write its text out yourself."},
                "text": {"type": "string", "description": "For speak, instead of tab_id: a summary, a selection or one part, without web addresses. It replaces what is being read."},
                "lang": {"type": "string", "description": "For speak: the language of the text, such as en or pt-BR."},
                "speed": {"type": "integer", "description": "For speak: percent, 50 to 300. 100 if left out."}
            }),
            json!(["action"]),
        ),
        _ => return None,
    })
}

pub(super) fn result(capability: &str, raw: &Value) -> Value {
    if capability == "browser.print" {
        return json!({"tab_id": raw["tab_id"].as_u64(), "note": "The print window opens when you have answered. Tell the person to press Print there, or to choose Save as PDF as the destination."});
    }
    let state = ["speaking", "paused", "silent"]
        .into_iter()
        .find(|state| raw["state"] == *state);
    let mut out = json!({"state": state});
    let (letters, of) = (raw["letters"].as_u64(), raw["of"].as_u64());
    if letters < of {
        out["note"] = json!(format!(
            "The text was too long. Only the first {} letters are being read.",
            letters.unwrap_or(0)
        ));
    }
    out
}

pub(super) fn advice(capability: &str, code: &str) -> Option<&'static str> {
    Some(match (capability, code) {
        ("browser.aloud", "unavailable") => {
            "Nothing is being read: this computer has no voice for it. Leave out lang, or tell the person."
        }
        ("browser.aloud", "not_found") => "Nothing is being read: the page has no text.",
        ("browser.aloud", "invalid_argument") => {
            "Nothing was done. speak needs either tab_id or text, and only speak takes them, lang and speed."
        }
        _ => return None,
    })
}
