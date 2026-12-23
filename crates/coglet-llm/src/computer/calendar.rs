//! The person's calendar. Event titles are private, and strangers can write them by
//! sending an invitation, so a turn that has read them can't reach the web any more.
pub const EVENTS: &str = "calendar.events";
pub const REFUSED: &str = "Not available in a turn that has read the calendar. The person can ask for it next, with the words to use.";

/// What a turn may still do once event titles are in the conversation: nothing that
/// takes an address or could carry words off this Mac.
pub fn allowed_after(capability: &str) -> bool {
    matches!(
        capability,
        EVENTS | "reminders.set" | "reminders.list" | "overlay.card" | "overlay.clear"
    )
}
