//! Conversation v5: reply words beside audio, and devices that want only the words.
use super::{FaceHandle, FacePresenceError, Result, send};
use coglet_proto::conversation::{Message, VERSION_V5};
use std::{sync::atomic::Ordering, time::Duration};
use tokio::sync::mpsc;

/// A text reply is sent whole, so a busy device's rejection only arrives after it.
const REJECTION_WINDOW: Duration = Duration::from_millis(500);

impl FaceHandle {
    /// Say `text` as a complete turn nobody asked for. `Ok(false)` when no face is present
    /// or the device rejected it, so the caller must keep the text.
    pub async fn speak_proactive(&self, turn_id: &str, text: &str) -> Result<bool> {
        let mut cancel = self.open_turn(turn_id).ok_or(FacePresenceError::Busy)?;
        let spoke = self.speak(turn_id, text, true).await;
        let accepted = matches!(spoke, Ok(true))
            && tokio::time::timeout(REJECTION_WINDOW, cancel.wait_for(|c| *c))
                .await
                .is_err();
        if accepted {
            self.finish_turn(turn_id).await?;
        } else if let Ok(mut turns) = self.shared.turns.lock() {
            turns.remove(turn_id);
        }
        spoke.map(|_| accepted)
    }
    /// Text the device may show while it plays `chunk`.
    pub(super) async fn caption(
        &self,
        version: u32,
        writer: &mpsc::Sender<Message>,
        turn_id: &str,
        chunk: u32,
        text: &str,
    ) -> Result<()> {
        if version < VERSION_V5 {
            return Ok(());
        }
        send(
            writer,
            Message::SpeechCaption {
                turn_id: turn_id.to_owned(),
                chunk,
                text: text.to_owned(),
            },
        )
        .await
    }
    pub(super) fn wants_audio(&self) -> bool {
        self.shared
            .session
            .lock()
            .is_ok_and(|s| s.as_ref().is_none_or(|s| s.audio.load(Ordering::SeqCst)))
    }
}
