//! Conversation v5: reply words beside audio, and devices that want only the words.
use super::{FaceHandle, Result, send};
use coglet_proto::conversation::{Message, VERSION_V5};
use std::sync::atomic::Ordering;
use tokio::sync::mpsc;

impl FaceHandle {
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
