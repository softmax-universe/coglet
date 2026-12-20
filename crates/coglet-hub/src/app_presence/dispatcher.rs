//! Local attention consumes durable check-ins as one bounded summary, not a
//! burst of raw held messages. A failed send retains the notification for retry.
use crate::{
    Kernel,
    face_presence::{FaceHandle, Result},
};

pub struct PresenceOutboxDispatcher;
impl PresenceOutboxDispatcher {
    pub async fn drain(kernel: &Kernel, cogent: &str, face: Option<FaceHandle>) -> Result<()> {
        let mut summarized = false;
        for entry in kernel.presence_pending_outbox().await? {
            if entry.cogent != cogent {
                continue;
            }
            if let Some(held) = entry.request["params"]["held"].as_array()
                && !held.is_empty()
                && !summarized
            {
                let Some(face) = &face else {
                    continue;
                };
                let turn = hex::encode(crate::face_presence::random16());
                let summary = format!(
                    "While you were away, {} update{} arrived.",
                    held.len(),
                    if held.len() == 1 { "" } else { "s" }
                );
                if !face.speak(&turn, &summary, true).await? {
                    continue;
                }
                if !face.finish_turn(&turn).await? {
                    continue;
                }
                summarized = true;
            }
            kernel.presence_ack_outbox(entry.id).await?;
        }
        Ok(())
    }
}
