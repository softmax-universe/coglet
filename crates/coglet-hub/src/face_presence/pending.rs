//! Active-app presence and the unread updates shown with it.
use super::{FaceHandle, FaceInbound, FacePresenceError, Result, send};
use coglet_proto::conversation::{
    Message, PendingDomainUpdate, PresenceBadge, PresenceSite, VERSION_V3, VERSION_V4, VERSION_V6,
    VERSION_V8,
};

impl FaceHandle {
    /// v9 replaces both legacy display frames. Keep pending bubbles in the same snapshot.
    pub async fn send_place_presence(
        &self,
        revision: u64,
        mut places: Vec<coglet_proto::conversation::PresencePlace>,
        pending_updates: Vec<PendingDomainUpdate>,
    ) -> Result<bool> {
        // Inline icons are optional. Bound their aggregate, not just each icon.
        let mut budget = 4096usize;
        for place in &mut places {
            if let Some(icon) = &place.icon {
                if icon.len() > budget {
                    place.icon = None;
                } else {
                    budget -= icon.len();
                }
            }
        }
        let mut update = Message::PlacePresence {
            revision,
            places,
            pending_updates,
        };
        // Existing pending entries can be large. Drop optional old item text to fit
        // the ordinary conversation frame, retaining counts and identities.
        if serde_json::to_vec(&update)
            .map_or(true, |v| v.len() > coglet_proto::conversation::MAX_FRAME)
            && let Message::PlacePresence {
                pending_updates, ..
            } = &mut update
        {
            for entry in pending_updates {
                entry.items.clear();
            }
        }
        if !update.valid() {
            return Err(FacePresenceError::Speech("invalid place presence".into()));
        }
        *self.shared.places.lock().unwrap() = Some(update.clone());
        let Some((version, writer)) = self.session().filter(|_| self.is_face_present()) else {
            return Ok(false);
        };
        if version < coglet_proto::conversation::VERSION_V9 {
            return Ok(false);
        }
        send(&writer, update).await?;
        Ok(true)
    }

    /// Apply a queued foreground observation only to its originating attachment.
    /// Hold the same lock as attach/detach through the backend mutation: a
    /// generation check alone would race a replacement while awaiting its writer.
    pub async fn foreground_changed(
        &self,
        backend: &crate::app_presence::AppPresenceBackend,
        event: FaceInbound,
    ) -> Result<()> {
        let FaceInbound::ForegroundChanged {
            generation,
            seq,
            app_bundle_id,
            app_name,
            ..
        } = event
        else {
            return Ok(());
        };
        let _transition = self.shared.transition.lock().await;
        let current = generation == self.generation() && self.is_face_present();
        if current {
            backend
                .foreground_with_name(seq, app_bundle_id, app_name)
                .await?;
        }
        Ok(())
    }

    /// Publish active-app presence (and v4 pending bubbles); replayed on attach.
    pub async fn send_presence_update(
        &self,
        revision: u64,
        active_app: &str,
        badge: Option<PresenceBadge>,
    ) -> Result<bool> {
        self.send_presence_update_with_pending(revision, active_app, badge, vec![])
            .await
    }
    pub async fn send_presence_update_with_pending(
        &self,
        revision: u64,
        active_app: &str,
        badge: Option<PresenceBadge>,
        pending_updates: Vec<PendingDomainUpdate>,
    ) -> Result<bool> {
        let update = Message::PresenceUpdate {
            revision,
            active_app: active_app.to_owned(),
            badge,
            pending_updates,
        };
        if !update.valid() {
            return Err(FacePresenceError::Speech("invalid presence update".into()));
        }
        if let Ok(mut latest) = self.shared.presence.lock() {
            if matches!(&*latest, Some(Message::PresenceUpdate { revision: old, .. }) if *old > revision)
            {
                return Ok(false);
            }
            *latest = Some(update.clone());
        }
        let Some((version, writer)) = self.session().filter(|_| self.is_face_present()) else {
            return Ok(false);
        };
        if version < VERSION_V3 {
            return Ok(false);
        }
        send(&writer, presence_for_version(update, version)).await?;
        Ok(true)
    }
    /// Publish the site the person is on, if any (v7). Replayed on attach.
    pub async fn send_site_presence(
        &self,
        revision: u64,
        site: Option<PresenceSite>,
    ) -> Result<bool> {
        let update = Message::SitePresence {
            revision,
            site: site.clone(),
        };
        if !update.valid() {
            return Err(FacePresenceError::Speech("invalid site presence".into()));
        }
        if let Ok(mut latest) = self.shared.site.lock() {
            match &*latest {
                // Most people are never on such a page. Say nothing until one is.
                None if site.is_none() => return Ok(false),
                Some(Message::SitePresence {
                    revision: old,
                    site: last,
                }) if *old > revision || *last == site => return Ok(false),
                _ => *latest = Some(update.clone()),
            }
        }
        let Some((version, writer)) = self.session().filter(|_| self.is_face_present()) else {
            return Ok(false);
        };
        if version < VERSION_V8 {
            return Ok(false);
        }
        send(&writer, update).await?;
        Ok(true)
    }
}
/// Leave out what an older device would refuse to decode.
pub(super) fn presence_for_version(mut update: Message, version: u32) -> Message {
    if let Message::PresenceUpdate {
        pending_updates, ..
    } = &mut update
    {
        if version < VERSION_V4 {
            pending_updates.clear();
        }
        if version < VERSION_V6 {
            for entry in pending_updates {
                entry.items.clear();
            }
        }
    }
    update
}
