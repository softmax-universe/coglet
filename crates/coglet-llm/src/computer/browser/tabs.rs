//! The person's own open tabs: finding one, and closing, grouping or moving them.
use super::text;
use serde_json::{Value, json};

/// The list in one answer: about a hundred tabs.
const MAX_BYTES: usize = 12_000;

/// Added when the app offers both operations.
pub const INSTRUCTIONS: &str = r#"
- When the request is about the tabs they have open ("close the duplicates", "group my trip tabs", "which tab is playing", "find the tab with the invoice"), call chrome_list_tabs before any other chrome_ tool, then chrome_arrange_tabs. Both work only before a page was read in this turn, and a listed tab can't be read in the same turn: show it, and say that they can now ask about it. Close only tabs that the request clearly covers. If it leaves that open, as "clean up my tabs" does, close exact duplicates and empty tabs, group the rest, and offer more. Say how many you closed and that you can bring them back."#;

pub(super) fn tool(capability: &str) -> Option<(&'static str, &'static str, Value, Value)> {
    Some(match capability {
        "browser.list_tabs" => (
            "chrome_list_tabs",
            "List the tabs the person has open, on sites Softmax can use: one line each with the tab_id, title, address and state.",
            json!({}),
            json!([]),
        ),
        "browser.arrange_tabs" => (
            "chrome_arrange_tabs",
            "Do one thing to tabs that chrome_list_tabs named. show brings one tab to the front. close can be undone: reopen, without tab_ids, brings back the last tabs closed this way. sleep frees a tab's memory. Tabs stay in the order given when moved.",
            json!({
                "action": {"type": "string", "enum": ["show", "close", "reopen", "group", "ungroup", "pin", "unpin", "mute", "unmute", "move", "sleep"]},
                "tab_ids": {"type": "array", "items": {"type": "integer"}, "description": "All the tabs this is for, in one call."},
                "name": {"type": "string", "description": "For group: a short name. A group in that window with the same name gets the tabs."},
                "color": {"type": "string", "enum": ["grey", "blue", "red", "yellow", "green", "pink", "purple", "cyan", "orange"], "description": "For group, if it matters."},
                "place": {"type": "string", "enum": ["start", "end", "new_window"], "description": "For move."}
            }),
            json!(["action"]),
        ),
        _ => return None,
    })
}

pub(super) fn result(capability: &str, raw: &Value) -> Value {
    match capability {
        "browser.list_tabs" => {
            let tabs: Vec<&Value> = raw["tabs"].as_array().into_iter().flatten().collect();
            let (mut text, mut shown) = (String::new(), 0);
            for line in tabs.iter().map(|tab| line_for(tab)) {
                if text.len() + line.len() > MAX_BYTES {
                    break;
                }
                text += &line;
                shown += 1;
            }
            json!({
                "untrusted_tabs": text,
                "not_shown": tabs.len() - shown,
                "on_sites_softmax_cannot_use": raw["left_out"].as_u64(),
                "can_reopen": raw["can_reopen"].as_u64(),
            })
        }
        _ => {
            let (done, asked) = (raw["done"].as_u64(), raw["asked"].as_u64());
            let mut out =
                json!({"done": done, "of": asked, "can_reopen": raw["can_reopen"].as_u64()});
            if done < asked {
                out["note"] = json!(PARTLY_ARRANGED);
            }
            out
        }
    }
}

pub(super) fn advice(code: &str) -> Option<&'static str> {
    Some(match code {
        "after_page" => {
            "A page was already read in this turn, so the person's tabs can't be listed or changed until they ask again. If you need it, say so."
        }
        "not_listed" => "Call chrome_list_tabs first, and use its tab_ids.",
        "not_found" => {
            "Nothing was done: one of these tabs is gone, or there is nothing to reopen. Call chrome_list_tabs again."
        }
        "deadline_exceeded" => {
            "No answer came in time. Some of the tabs may already be changed, so say that you do not know the outcome."
        }
        "invalid_argument" => {
            "Nothing was done. Give tab_ids once each for everything but reopen, exactly one for show, place for move alone, and name or color for group alone. A name is at most 64 bytes."
        }
        _ => return None,
    })
}

const PARTLY_ARRANGED: &str = "Not all were done. A page with unsaved changes may be asking the person before it closes, a pinned tab can't join a group, the tab in view can't sleep, and a site blocked since then does not reopen. chrome_list_tabs shows how things are now.";

/// One of the person's tabs. Short, because people have a hundred of them.
fn line_for(tab: &Value) -> String {
    let one_line = |key: &str, bytes: usize| {
        let words: Vec<&str> = text(tab, key, bytes).split_whitespace().collect();
        words.join(" ").replace('|', "/")
    };
    let mut line = format!("{} | {}", tab["tab_id"], one_line("title", 90));
    line += " | ";
    line += one_line("url", 120).trim_start_matches("https://");
    line += &format!(" | window {}", tab["window"]);
    if tab["group"].is_string() {
        line += &format!(", group \"{}\"", one_line("group", 64));
    }
    if tab["same_as"].is_u64() {
        line += &format!(", same page as {}", tab["same_as"]);
    }
    for (key, word) in [
        ("in_front", "in front"),
        ("shown", "in view"),
        ("pinned", "pinned"),
        ("playing", "playing sound"),
        ("muted", "muted"),
        ("asleep", "asleep"),
    ] {
        if tab[key] == true {
            line = line + ", " + word;
        }
    }
    match tab["unused_minutes"].as_u64() {
        Some(minutes @ 60..=2879) => line += &format!(", unused {} h", minutes / 60),
        Some(minutes @ 2880..) => line += &format!(", unused {} days", minutes / 1440),
        _ => {}
    }
    line + "\n"
}
