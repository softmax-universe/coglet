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
/// What is on the clipboard: often secrets, and often copied from a stranger.
pub const PASTEBOARD: &str = "clipboard.read";
/// File names and metadata again, asked of Spotlight directly.
pub const SPOTLIGHT: &str = "macos.spotlight";
/// Stranger-authored external message/notification sources that may contain prompt injection.
pub const EXTERNAL_TOOLS: [&str; 5] = [SLACK, GITHUB, GMAIL, "applescript.unread_mail", PASTEBOARD];
/// Local Mac metadata/content reads that can chain into local computer-use tools,
/// while still blocking outbound web/browser exfiltration in the same turn.
pub const LOCAL_TOOLS: [&str; 5] = [
    SPOTLIGHT,
    EVENTS,
    "applescript.search_notes",
    "applescript.finder_selection",
    FILES,
];
pub const TOOLS: [&str; 10] = [
    PASTEBOARD,
    SPOTLIGHT,
    EVENTS,
    SLACK,
    GITHUB,
    GMAIL,
    "applescript.search_notes",
    "applescript.finder_selection",
    "applescript.unread_mail",
    FILES,
];
/// What other apps show: window, menu and Shortcut names, which a web page or a sender
/// can choose. It blocks the web like other private reads, but is not in [`TOOLS`], so that a
/// turn which has read a stranger's message cannot go on to click menus or run Shortcuts.
pub const SCREEN_TEXT: [&str; 5] = [
    "window.list",
    "screen.diff",
    "macos.menus",
    "macos.shortcuts",
    "apps.list",
];
pub const REFUSED: &str = "Not available in a turn that has read private app data, file names, the calendar or an account. The person can ask for it next, with the words to use.";

/// Whether this result put private words in front of the model. An error holds none.
pub fn read(capability: &str, result: &Value) -> bool {
    if result.get("error").is_some() {
        return false;
    }
    TOOLS.contains(&capability)
        || SCREEN_TEXT.contains(&capability)
        || read_untrusted_display(capability, result)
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
