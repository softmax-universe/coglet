//! Check-ins retain bounded background context, never unsolicited Face speech.
use super::AppPresenceBackend;
use crate::{
    Kernel,
    face_presence::{FaceHandle, Result},
};

pub struct PresenceOutboxDispatcher;
impl PresenceOutboxDispatcher {
    pub async fn drain(
        kernel: &Kernel,
        cogent: &str,
        face: Option<FaceHandle>,
        backend: &AppPresenceBackend,
    ) -> Result<()> {
        for entry in kernel.presence_pending_outbox().await? {
            if entry.cogent != cogent {
                continue;
            }
            if let Some(held) = entry.request["params"]["held"].as_array()
                && !held.is_empty()
            {
                // Keep durable check-ins until the local Face is connected.
                if face.is_none() || !backend.face_present() {
                    continue;
                }
                for item in held {
                    if let Some((domain, text)) = backend.held_domain_update(
                        item,
                        entry.request["params"]["status"]["domain"].as_str(),
                        entry.recipient_coglet.as_deref(),
                    ) {
                        backend.retain_domain_update(
                            super::backend::update_order(item),
                            domain,
                            text,
                        );
                    }
                }
            }
            kernel.presence_ack_outbox(entry.id).await?;
        }
        Ok(())
    }
}
