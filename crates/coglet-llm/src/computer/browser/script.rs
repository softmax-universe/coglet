//! Scripts that make something work on a page, such as a button that sorts. The app shows
//! the person the code of each one and asks (ADR-0073).
//! The instructions and the arguments are chromelet's, in `shared/`: see `scripts/chromelet.py`.
use super::clip;
use serde_json::{Map, Value, json};

const ADD: &str = "browser.add_script";

/// Added when the app offers it.
pub const INSTRUCTIONS: &str = include_str!("shared/script.txt");
/// The tool's arguments.
const ARGUMENTS: &str = include_str!("shared/script.json");

pub fn tool(capability: &str) -> Option<(&'static str, &'static str, Value, Value)> {
    (capability == ADD).then(|| (
        "chrome_add_script",
        "Run JavaScript that you write in the page last shown for tab_id, once, after the person approves the code. Returns what it returned. What it adds is gone when the page reloads.",
        serde_json::from_str(ARGUMENTS).unwrap_or_default(),
        json!(["tab_id", "code", "summary"]),
    ))
}

/// A reply that was cut off has no code, and nobody should be asked about that.
pub fn check(args: &Map<String, Value>) -> Result<(), &'static str> {
    let there = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .is_some_and(|text| !text.trim().is_empty())
    };
    if there("code") && there("summary") {
        return Ok(());
    }
    Err(
        "code or summary is missing, or the code was too long to write in one reply. Nothing was run. Write shorter code",
    )
}

/// What to do about a script that didn't run.
pub fn advice(capability: &str, code: &str) -> Option<&'static str> {
    if capability != ADD {
        return None;
    }
    Some(match code {
        "turned_off" => {
            "Chrome has its own switch for this. Tell the person to open the Softmax extension's page in Chrome, go to \"Working buttons and widgets\" and turn it on there. That page also says if Chrome is too old for this."
        }
        "invalid_argument" => {
            "Not run. The code may not have javascript: addresses, script, iframe, object or embed parts, on... attributes, invisible characters or more than 10 blank lines in a row, and at most 16384 bytes. The summary must be one line."
        }
        "permission_denied" => {
            "Refused. Usually the page takes a password or payment, or the site is marked sensitive. If the tab is on another page now, the script may have run. Say so, and do not try again."
        }
        _ => return None,
    })
}

/// How the script ended. The page's words can be in what it returned.
pub fn result(raw: &Value) -> Value {
    let script = &raw["script"];
    json!({
        "ran": script["ok"] == true,
        "untrusted_result": clip(script["text"].as_str().unwrap_or(""), 2_048),
        "note": "Take a chrome_snapshot to see what the page shows now.",
    })
}
