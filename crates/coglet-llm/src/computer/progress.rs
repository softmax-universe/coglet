//! The kind of step a turn is in, for a face to show while there are no words yet.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Waiting for the model.
    Thinking,
    Searching,
    Reading,
    Working,
}
impl Step {
    /// What running `capability` is. One that isn't known to look something up is work.
    pub fn of(capability: &str) -> Self {
        match capability {
            "files.find" | "slack.search" | "applescript.search_notes" => Self::Searching,
            "screen.active_window"
            | "display.list"
            | "music.now_playing"
            | "system.battery_disk"
            | "applescript.finder_selection"
            | "applescript.unread_mail"
            | "reminders.list"
            | "calendar.events"
            | "github.notifications"
            | "gmail.unread"
            | "browser.list_tabs"
            | "browser.picture"
            | "browser.watches"
            | "browser.snapshot"
            | "browser.extract"
            | "browser.query"
            | "browser.kept"
            | "browser.downloads"
            | "browser.bookmarks"
            | "browser.history"
            | "browser.cookies" => Self::Reading,
            _ => Self::Working,
        }
    }
}
