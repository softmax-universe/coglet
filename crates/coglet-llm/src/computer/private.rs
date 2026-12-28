//! What the person's calendar and accounts hold. It is private, and strangers can write some
//! of it, by sending an invitation or a message. So a turn that has read any of it can't
//! reach the web any more.
use serde_json::Value;

pub const EVENTS: &str = "calendar.events";
/// Messages in Slack. The hub reads this and the next two itself, not the app.
pub const SLACK: &str = "slack.search";
pub const GITHUB: &str = "github.notifications";
pub const GMAIL: &str = "gmail.search";
pub const TOOLS: [&str; 7] = [
    EVENTS,
    SLACK,
    GITHUB,
    GMAIL,
    "applescript.search_notes",
    "applescript.finder_selection",
    "applescript.unread_mail",
];
pub const REFUSED: &str = "Not available in a turn that has read private app data, the calendar or an account. The person can ask for it next, with the words to use.";

/// Whether this result put private words in front of the model. An error holds none.
pub fn read(capability: &str, result: &Value) -> bool {
    TOOLS.contains(&capability) && result.get("error").is_none()
}

/// What a turn may still do after that: read more of the same, which only the person's own
/// calendar and accounts hear of, and set a reminder. Nothing that takes an address or shows
/// a link. A text card can hold one.
pub fn allowed_after(capability: &str) -> bool {
    TOOLS.contains(&capability) || matches!(capability, "reminders.set" | "reminders.list")
}
