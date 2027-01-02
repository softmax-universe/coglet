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
            "files.find"
            | "slack.search"
            | "gmail.search"
            | "googledrive.search"
            | "googlecontacts.search"
            | "applescript.search_notes"
            | "web.search"
            | "web.search_images"
            | "web.search_videos" => Self::Searching,
            "web.fetch"
            | "screen.active_window"
            | "display.list"
            | "music.now_playing"
            | "system.battery_disk"
            | "applescript.finder_selection"
            | "applescript.unread_mail"
            | "reminders.list"
            | "calendar.events"
            | "github.notifications"
            | "googlecalendar.events"
            | "googledocs.read"
            | "googlesheets.read"
            | "googleslides.read"
            | "googletasks.list"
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
#[cfg(test)]
mod tests {
    use super::Step;

    #[test]
    fn only_known_lookups_are_searching_or_reading() {
        assert_eq!(Step::of("gmail.search"), Step::Searching);
        assert_eq!(Step::of("web.search_videos"), Step::Searching);
        assert_eq!(Step::of("web.fetch"), Step::Reading);
        assert_eq!(Step::of("browser.extract"), Step::Reading);
        assert_eq!(Step::of("apps.launch"), Step::Working);
        assert_eq!(Step::of("added.later"), Step::Working);
    }
}
