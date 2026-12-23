//! Videos and sounds in a tab, and text saved as a file.
use super::text;
use serde_json::{Value, json};

pub(super) fn tool(capability: &str) -> Option<(&'static str, &'static str, Value, Value)> {
    Some(match capability {
        "browser.media" => (
            "chrome_media",
            "Control a video or sound in a tab. look lists the players, the likeliest first. All actions return how the players are now. Not for players inside a frame.",
            json!({
                "tab_id": {"type": "integer"},
                "action": {"type": "string", "enum": ["look", "play", "pause", "seek", "skip", "speed", "volume", "mute", "unmute", "captions_on", "captions_off"]},
                "value": {"type": ["number", "string"], "description": "seek: seconds from the start. skip: seconds, below 0 to go back. speed: 0.25 to 4. volume: 0 to 100. captions_on: a language from languages, if it matters."},
                "player": {"type": "integer", "description": "Its number from look. Leave out for the first."}
            }),
            json!(["tab_id", "action"]),
        ),
        "browser.save_text" => (
            "chrome_save_text",
            "Save text that you wrote or collected as a new file in the person's Downloads folder. Only when they asked for a file. For many rows, use save in chrome_code instead.",
            json!({
                "name": {"type": "string", "description": "A short file name that ends in .csv, .tsv, .txt, .md or .json."},
                "text": {"type": "string"}
            }),
            json!(["name", "text"]),
        ),
        _ => return None,
    })
}

const PROBLEMS: [(&str, &str); 5] = [
    (
        "needs_press",
        "Chrome starts sound only after a person has used the page. Keep the tab as waiting and ask them to press play once.",
    ),
    (
        "loading",
        "Chrome loads a video only once its tab has been in front. This setting is kept until then. Keep the tab and ask them to open it.",
    ),
    (
        "no_captions",
        "This player offers no captions that can be reached.",
    ),
    (
        "no_such_language",
        "Captions in that language are not offered here. languages names what there is.",
    ),
    ("failed", "The player could not play this."),
];

pub(super) fn result(raw: &Value) -> Value {
    let players = raw["players"].as_array().into_iter().flatten();
    let players: Vec<Value> = players.enumerate().map(|(n, player)| {
        let known = |key: &str, words: &[&'static str]| words.iter().copied().find(|word| player[key] == *word);
        let languages = player["languages"].as_array().into_iter().flatten().filter_map(Value::as_str);
        let mut out = json!({
            "player": n,
            "kind": known("kind", &["video", "audio"]),
            "playing": player["playing"] == true,
            "at": clock(&player["at_s"]),
            "length": clock(&player["length_s"]),
            "speed": player["speed"].as_f64(),
            "volume": player["volume"].as_u64(),
            "muted": player["muted"] == true,
            "captions": known("captions", &["on", "off", "none", "unknown"]),
            "untrusted_languages": languages.map(|name| super::clip(name, 32)).collect::<Vec<_>>(),
        });
        if player["live"] == true {
            out["live"] = json!(true);
        }
        out
    }).collect();
    let mut out = json!({"tab_id": raw["tab_id"].as_u64(), "players": players});
    let problem = PROBLEMS.iter().find(|(name, _)| raw["problem"] == *name);
    if let Some((name, note)) = problem {
        out["problem"] = json!(name);
        out["note"] = json!(note);
    } else if players.is_empty() {
        out["note"] = json!(NO_PLAYER);
    }
    out
}
const NO_PLAYER: &str = "No video or sound was found. It may be inside a frame, which can't be reached, or start only after a click on the page.";

/// Seconds and the form people say, such as 12:40.
fn clock(seconds: &Value) -> Option<String> {
    let all = seconds.as_f64()?.max(0.0) as u64;
    let (hours, minutes, seconds) = (all / 3600, all / 60 % 60, all % 60);
    Some(match hours {
        0 => format!("{minutes}:{seconds:02} ({all} s)"),
        _ => format!("{hours}:{minutes:02}:{seconds:02} ({all} s)"),
    })
}

pub(super) fn saved(raw: &Value) -> Value {
    json!({"saved_as": text(raw, "file", 256), "folder": "Downloads", "bytes": raw["bytes"].as_u64()})
}

pub(super) fn advice(capability: &str, code: &str) -> Option<&'static str> {
    Some(match (capability, code) {
        ("browser.media", "not_found") => NO_PLAYER,
        ("browser.media", "invalid_argument") => {
            "Nothing was done. value must be a number in the range of the action, and only seek, skip, speed, volume and captions_on take one."
        }
        ("browser.save_text", "invalid_argument") => {
            "Not saved. The name needs letters or digits first, no folder and no two dots in a row, at most 120 bytes, and .csv, .tsv, .txt, .md or .json at the end. The text can't be empty."
        }
        ("browser.save_text", "resource_exhausted") => {
            "Not saved: more than 1 MB of text, or ten files in this request already."
        }
        _ => return None,
    })
}
