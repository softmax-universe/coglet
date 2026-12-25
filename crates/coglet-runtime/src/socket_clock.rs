//! Clock for the pump's absolute deadlines. A test can hold it still on its own
//! thread and move it explicitly, so runner speed cannot expire a session.
use std::time::Instant;

#[cfg(test)]
thread_local! {
    pub(super) static TEST_NOW: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

pub(super) fn deadline_now() -> Instant {
    #[cfg(test)]
    if let Some(now) = TEST_NOW.get() {
        return now;
    }
    Instant::now()
}
