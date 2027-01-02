//! What the person's calendar, accounts and file names hold. It is private, and strangers can
//! write some of it, by sending an invitation, a message or a file. So a turn that has read any
//! of it can't reach the web any more.
use serde_json::Value;

pub const EVENTS: &str = "calendar.events";
/// Messages in Slack. The hub reads this and the next two itself, not the app.
pub const SLACK: &str = "slack.search";
pub const GITHUB: &str = "github.notifications";
pub const GMAIL: &str = "gmail.search";
/// The person's Google account beyond mail, which the hub reads too.
pub const CALENDAR: &str = "googlecalendar.events";
pub const DRIVE: &str = "googledrive.search";
pub const DOCS: &str = "googledocs.read";
pub const SHEETS: &str = "googlesheets.read";
pub const SLIDES: &str = "googleslides.read";
pub const CONTACTS: &str = "googlecontacts.search";
pub const TASKS: &str = "googletasks.list";
/// Names of files on the Mac. Whoever sent or published a file chose its name.
pub const FILES: &str = "files.find";
/// Stranger-authored external message/notification sources that may contain prompt injection.
pub const EXTERNAL_TOOLS: [&str; 11] = [
    SLACK,
    GITHUB,
    GMAIL,
    CALENDAR,
    DRIVE,
    DOCS,
    SHEETS,
    SLIDES,
    CONTACTS,
    TASKS,
    "applescript.unread_mail",
];
/// Local Mac metadata/content reads that can chain into local computer-use tools,
/// while still blocking outbound web/browser exfiltration in the same turn.
pub const LOCAL_TOOLS: [&str; 4] = [
    EVENTS,
    "applescript.search_notes",
    "applescript.finder_selection",
    FILES,
];
pub const TOOLS: [&str; 15] = [
    EVENTS,
    SLACK,
    GITHUB,
    GMAIL,
    "applescript.search_notes",
    "applescript.finder_selection",
    "applescript.unread_mail",
    FILES,
    CALENDAR,
    DRIVE,
    DOCS,
    SHEETS,
    SLIDES,
    CONTACTS,
    TASKS,
];
pub const REFUSED: &str = "Not available in a turn that has read private app data, file names, the calendar or an account. The person can ask for it next, with the words to use.";

/// Whether this result put private words in front of the model. An error holds none.
pub fn read(capability: &str, result: &Value) -> bool {
    if result.get("error").is_some() {
        return false;
    }
    TOOLS.contains(&capability) || read_untrusted_display(capability, result)
}

/// Whether this result came from stranger-authored external messages or untrusted display
/// selections, which must also gate high-privilege host execution in the same turn.
pub fn read_external(capability: &str, result: &Value) -> bool {
    if result.get("error").is_some() {
        return false;
    }
    EXTERNAL_TOOLS.contains(&capability) || read_untrusted_display(capability, result)
}

fn read_untrusted_display(capability: &str, result: &Value) -> bool {
    // Scene part names, like PDF selections, can contain private sender-controlled text.
    matches!(
        capability,
        "display.show_3d" | "display.update_3d" | "display.read_whiteboard"
    ) || match capability {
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
}

/// What a turn may still do after reading external-sender messages or untrusted display content:
/// read more of the same and set a reminder. High-privilege host execution and web exfiltration
/// remain refused.
pub fn allowed_after(capability: &str) -> bool {
    TOOLS.contains(&capability) || matches!(capability, "reminders.set" | "reminders.list")
}

/// What a turn may still do after reading local Mac private data (`files.find`, `calendar.events`,
/// `applescript.finder_selection`, `applescript.search_notes`): chain into local computer-use
/// capabilities while still blocking outbound web/browser exfiltration and legacy display/open tools.
pub fn allowed_after_local(capability: &str) -> bool {
    allowed_after(capability) || super::is_desktop_computer_use(capability)
}
