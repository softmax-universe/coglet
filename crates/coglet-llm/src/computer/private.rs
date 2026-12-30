//! What the person's calendar, accounts and file names hold. It is private, and strangers can
//! write some of it, by sending an invitation, a message or a file. So a turn that has read any
//! of it can't reach the web any more.
use serde_json::Value;

pub const EVENTS: &str = "calendar.events";
/// Messages in Slack. The hub reads this and the next two itself, not the app.
pub const SLACK: &str = "slack.search";
pub const GITHUB: &str = "github.notifications";
pub const GMAIL: &str = "gmail.search";
/// Names of files on the Mac. Whoever sent or published a file chose its name.
pub const FILES: &str = "files.find";
pub const TOOLS: [&str; 8] = [
    EVENTS,
    SLACK,
    GITHUB,
    GMAIL,
    "applescript.search_notes",
    "applescript.finder_selection",
    "applescript.unread_mail",
    FILES,
];
pub const REFUSED: &str = "Not available in a turn that has read private app data, file names, the calendar or an account. The person can ask for it next, with the words to use.";

/// Whether this result put private words in front of the model. An error holds none.
pub fn read(capability: &str, result: &Value) -> bool {
<<<<<<< abd0dcc3f4cc719e475af3e2989b872302d4db4d
    if result.get("error").is_some() {
        return false;
    }
    TOOLS.contains(&capability)
        || match capability {
            "display.show_pdf" | "display.update_pdf" => has_pdf_selection(result),
            "display.list" => result
                .get("surfaces")
                .and_then(Value::as_array)
                .is_some_and(|surfaces| surfaces.iter().any(has_pdf_selection)),
            _ => false,
        }
}

fn has_pdf_selection(surface: &Value) -> bool {
    surface
        .pointer("/state/selection")
        .and_then(Value::as_str)
        .is_some_and(|selection| !selection.is_empty())
=======
    // Scene part names come from local model files and can contain a sender's instructions.
    // These tools also change windows, so do not add them to TOOLS (allowed_after's read set).
    (TOOLS.contains(&capability) || matches!(capability, "display.show_3d" | "display.update_3d"))
        && result.get("error").is_none()
>>>>>>> 42680a332e20c782cdb4cf09a3b4146ff210b31c
}

/// What a turn may still do after that: read more of the same, which only the person's own
/// calendar and accounts hear of, and set a reminder. Nothing that takes an address or shows
/// a link. A text card can hold one.
pub fn allowed_after(capability: &str) -> bool {
    TOOLS.contains(&capability) || matches!(capability, "reminders.set" | "reminders.list")
}
