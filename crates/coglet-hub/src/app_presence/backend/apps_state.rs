//! What the backend holds of the person's apps with a runtime, and the place one is shown as.
use super::{AppPresenceBackend, Local, Result};
use crate::app_presence::{apps, place::page_name, unread};
use coglet_proto::conversation::{DeviceAttribution, PresencePlace};
use iroh::EndpointId;

impl AppPresenceBackend {
    /// Takes the person's apps on this computer as they are now. An empty list forgets them.
    pub async fn set_runtime_apps(&self, apps: Vec<apps::RuntimeApp>) -> Result<()> {
        self.change_apps(|l| {
            l.ready.retain(|app| apps.contains(app));
            l.apps = apps;
        })
        .await
    }
    /// This exact destination answered a probe; stale completions cannot confirm a new one.
    pub async fn runtime_app_ready(&self, app: &apps::RuntimeApp) -> Result<()> {
        self.change_apps(|l| {
            if l.apps.contains(app) && !l.ready.contains(app) {
                l.ready.push(app.clone());
            }
        })
        .await
    }
    /// This destination did not answer; show it again only once it answers a probe.
    pub async fn runtime_app_silent(&self, app: &apps::RuntimeApp) -> Result<()> {
        self.change_apps(|l| l.ready.retain(|a| a != app))
            .await
    }
    /// The app in front that has yet to answer a probe.
    pub(in crate::app_presence) fn unconfirmed_app(&self) -> Option<apps::RuntimeApp> {
        let l = self.local.lock().unwrap();
        front_app(&l, &l.foreground)
            .filter(|a| !l.ready.contains(&a.runtime_id))
            .cloned()
    }
    /// The app that a question asked at `seq` is for, if one that answers was in front.
    pub fn runtime_app_at(&self, seq: Option<u64>) -> Option<apps::RuntimeApp> {
        let l = self.local.lock().unwrap();
        let pinned = match seq {
            Some(seq) => Some(l.ring.iter().find(|(s, ..)| *s == seq)?.3.as_ref()?),
            None => None,
        };
        let bundle = pinned.map_or(l.foreground.as_str(), |a| &a.app_claim.app_id);
        front_app(&l, bundle)
            .filter(|a| l.ready.contains(&a.runtime_id) && pinned.is_none_or(|p| p == *a))
            .cloned()
    }
    /// Like pages, apps are display facts and never enter a durable presence transition.
    async fn change_apps(&self, change: impl FnOnce(&mut Local)) -> Result<()> {
        let _writer = self.writer.lock().await;
        let before = self.places();
        change(&mut self.local.lock().unwrap());
        if self.places() != before {
            let revision = self.tx.borrow().revision;
            let cogent = self.cogent.clone();
            let pending = self.store(move |s| unread::pending(s, &cogent)).await?;
            self.publish_presence_update(revision, pending).await?;
        }
        Ok(())
    }
}

/// The one window of the app `bundle` to ask, unless a local companion has that app.
pub(super) fn front_app<'a>(l: &'a Local, bundle: &str) -> Option<&'a apps::RuntimeApp> {
    let local = l
        .domains
        .iter()
        .any(|(name, d)| name != "computer" && d.rules.iter().any(|r| r.app_bundle_id == bundle));
    apps::the_one(&l.apps, bundle).filter(|_| l.face_present && !local)
}
/// The place shown for `app`, which is in front on `host`.
pub(super) fn place(app: &apps::RuntimeApp, host: EndpointId) -> PresencePlace {
    PresencePlace {
        // No local domain can have this id: theirs hold no `:`.
        id: format!("app:runtime:{}", app.app_claim.app_id),
        device: Some(host.to_string()),
        attribution: DeviceAttribution::Reported,
        name: page_name(
            Some(app.app_claim.display_name.clone()),
            &app.app_claim.app_id,
        ),
        icon: None,
        coglets: vec![],
        in_front: true,
    }
}
