//! "Tell me when": pages that the extension looks at again later, by itself.
use super::text;
use serde_json::{Map, Value, json};

/// Added when the app offers it.
pub const INSTRUCTIONS: &str = r#"
- "Tell me when the price drops" or "watch this page": use chrome_watch. Chrome then looks again by itself and shows the person a notification. Never say that you will check later yourself."#;

pub(super) fn tool(capability: &str) -> Option<(&'static str, &'static str, Value, Value)> {
    Some(match capability {
        "browser.watch" => (
            "chrome_watch",
            "Have Chrome look at one part of this page again and again, and notify the person when the rule is met. It lasts 30 days and works while Chrome is open. The answer shows the text there now: check that it is the right part.",
            json!({
                "tab_id": {"type": "integer"},
                "name": {"type": "string", "description": "What the notification says it is about, such as Nova lamp under 50 euros."},
                "xpath": {"type": "string", "description": "The part to read, tried with chrome_query first. Use an id, a class or a label near it, never the text that is there now."},
                "when": {"type": "string", "enum": ["changes", "below", "above", "says", "gone"], "description": "below and above compare the first number in the part. says and gone look for a text in it."},
                "value": {"type": "string", "description": "The text, or a plain number such as 1299.50. Leave out for changes."},
                "every_min": {"type": "integer", "description": "Minutes between looks, 15 to 10080. 60 if left out."}
            }),
            json!(["tab_id", "name", "xpath", "when"]),
        ),
        "browser.watches" => (
            "chrome_watches",
            "List what Chrome is watching for the person, or stop one by its id.",
            json!({
                "action": {"type": "string", "enum": ["list", "stop"]},
                "id": {"type": "string"}
            }),
            json!(["action"]),
        ),
        _ => return None,
    })
}

pub(super) fn request(args: &mut Map<String, Value>) {
    if let Some(number) = args.get("value").filter(|value| value.is_number()) {
        let number = number.to_string();
        args.insert("value".into(), json!(number));
    }
}

pub(super) fn result(capability: &str, raw: &Value) -> Value {
    if capability == "browser.watch" {
        let mut out =
            json!({"tab_id": raw["tab_id"].as_u64(), "untrusted_text_now": text(raw, "now", 200)});
        if raw["already"] == true {
            out["watching"] = json!(false);
            out["note"] =
                json!("This is true already, so nothing is being watched. Tell the person.");
        } else {
            out["watching"] = json!(true);
        }
        return out;
    }
    let states = ["on", "done", "lost", "blocked", "over"];
    let rules = ["changes", "below", "above", "says", "gone"];
    let known = |words: &[&'static str], value: &Value| {
        words
            .iter()
            .copied()
            .find(|word| value.as_str() == Some(word))
    };
    let all = raw["watches"].as_array().into_iter().flatten().take(20);
    let all: Vec<Value> = all
        .map(|one| {
            json!({
                "id": text(one, "id", 64),
                "untrusted_name": text(one, "name", 80),
                "site": text(one, "site", 256),
                "when": known(&rules, &one["when"]),
                "untrusted_value": text(one, "value", 200),
                "untrusted_text_now": text(one, "now", 200),
                "every_min": one["every_min"].as_u64(),
                "checked_min_ago": one["checked_min_ago"].as_u64(),
                "state": known(&states, &one["state"]),
            })
        })
        .collect();
    json!({"watches": all})
}

pub(super) fn advice(capability: &str, code: &str) -> Option<&'static str> {
    Some(match (capability, code) {
        ("browser.watch", "not_found") => {
            "Nothing is being watched: that XPath finds no text. Try it with chrome_query first."
        }
        ("browser.watch", "invalid_argument") => {
            "Nothing is being watched. Check the XPath with chrome_query. below and above need a number as value and one in the part. says and gone need a text, changes takes none. every_min is 15 to 10080."
        }
        ("browser.watch", "resource_exhausted") => {
            "Nothing new is being watched. Either 20 watches are running, which chrome_watches shows, and the person has to choose one to stop, or the XPath took too long and has to be simpler."
        }
        ("browser.watch", "permission_denied") => {
            "Nothing is being watched. Softmax may not use this site, or it is a sensitive one, and those are never opened in the background."
        }
        ("browser.watch", "deadline_exceeded") => {
            "It may be watched or not. List them with chrome_watches before you try again."
        }
        ("browser.watches", "not_found") => "There is no such watch. List them again.",
        _ => return None,
    })
}
