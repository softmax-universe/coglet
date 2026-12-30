//! Moods, and conversation v10's step of a turn that has no words yet.
use super::{FaceHandle, Result, Turn, send};
use coglet_proto::conversation::{Message, Mood, ProgressStep, VERSION_V10, older_mood};
use std::time::Duration;
use tokio::{sync::mpsc, time::Instant};

/// A turn's steps are sent no closer together than this. The latest one waits.
const APART: Duration = Duration::from_millis(250);

#[derive(Default)]
pub(super) struct Progress {
    /// Words are going out, or the last ones have.
    words: bool,
    generation: u64,
    emitted: bool,
    /// The step that the turn is in and the device doesn't know of.
    next: Option<ProgressStep>,
    sent: Option<ProgressStep>,
    sent_at: Option<Instant>,
    /// A task will send `next`.
    waiting: bool,
}
impl Progress {
    /// Sends `next` if it is due, else says how long it has to wait. Never blocks:
    /// a step that finds the writer full is not worth holding up words for.
    fn flush(&mut self, turn_id: &str, writer: &mpsc::Sender<Message>) -> Option<Duration> {
        let step = self.next.filter(|step| Some(*step) != self.sent)?;
        let early = self
            .sent_at
            .and_then(|at| APART.checked_sub(at.elapsed()))
            .filter(|wait| !wait.is_zero());
        if early.is_some() {
            return early;
        }
        let message = Message::TurnProgress {
            turn_id: turn_id.to_owned(),
            step,
        };
        if writer.try_send(message).is_ok() {
            self.emitted = true;
            self.sent = Some(step);
            self.sent_at = Some(Instant::now());
        }
        None
    }
}

impl FaceHandle {
    /// Shows `mood` in `turn_id`, any number of times in one reply. A device older
    /// than v10 gets the nearest expression it has.
    pub async fn mood(&self, turn_id: &str, mood: Mood) -> Result<bool> {
        let Some((version, writer)) = self.session().filter(|_| self.is_face_present()) else {
            return Ok(false);
        };
        if self.open_turn(turn_id).is_none() {
            return Ok(false);
        }
        let name = if version < VERSION_V10 {
            older_mood(&mood.name).to_owned()
        } else {
            mood.name
        };
        send(
            &writer,
            Message::FaceMood {
                turn_id: turn_id.to_owned(),
                name,
                intensity: mood.intensity,
                duration_ms: mood.duration_ms,
            },
        )
        .await?;
        self.with_turn(turn_id, |t| t.mood_emitted = true);
        Ok(true)
    }

    /// The session that takes steps, if the device declared v10.
    fn progress_writer(&self) -> Option<mpsc::Sender<Message>> {
        self.session()
            .filter(|(version, _)| *version >= VERSION_V10 && self.is_face_present())
            .map(|(_, writer)| writer)
    }

    /// Opens `turn_id` for [`progress`](Self::progress). Call it before the turn's
    /// first step: a step of a turn that was cancelled or ended is dropped.
    pub fn track_progress(&self, turn_id: &str) {
        if self.progress_writer().is_some() {
            self.open_turn(turn_id);
            self.with_turn(turn_id, |t| t.progress.generation = self.generation());
        }
    }

    /// A step of `turn_id` starts now. Call it from the Tokio runtime or one of its
    /// blocking threads.
    pub fn progress(&self, turn_id: &str, step: ProgressStep) {
        let Some(writer) = self.progress_writer() else {
            return;
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let Ok(mut turns) = self.shared.turns.lock() else {
            return;
        };
        let Some(turn) = turns
            .get_mut(turn_id)
            .filter(|t| open(t) && t.progress.generation == self.generation())
        else {
            return;
        };
        turn.progress.next = Some(step);
        if turn.progress.waiting {
            return;
        }
        let Some(wait) = turn.progress.flush(turn_id, &writer) else {
            return;
        };
        turn.progress.waiting = true;
        drop(turns);
        let (face, turn_id) = (self.clone(), turn_id.to_owned());
        let generation = self.generation();
        runtime.spawn(async move {
            tokio::time::sleep(wait).await;
            let writer = face.progress_writer();
            // The lock is held while sending, so no step follows the end of its turn.
            if let Ok(mut turns) = face.shared.turns.lock()
                && generation == face.generation()
                && let Some(turn) = turns.get_mut(&turn_id)
            {
                turn.progress.waiting = false;
                if let Some(writer) = writer.filter(|_| open(turn)) {
                    turn.progress.flush(&turn_id, &writer);
                }
            }
        });
    }

    pub(super) fn progressed(turn: &Turn) -> bool {
        turn.progress.emitted
    }

    pub(super) fn words_begin(&self, turn_id: &str) {
        self.with_turn(turn_id, |t| {
            t.progress.words = true;
            t.progress.next = None;
            // Words replace the step on the device, so the next one is news.
            t.progress.sent = None;
        });
    }
    pub(super) fn words_end(&self, turn_id: &str, last: bool) {
        self.with_turn(turn_id, |t| t.progress.words = last);
    }
}

fn open(turn: &Turn) -> bool {
    !*turn.cancel.borrow() && !turn.progress.words
}

#[cfg(test)]
#[path = "expression_tests.rs"]
mod tests;
