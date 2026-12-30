use super::{AppPresenceBackend, Local, Result};
use crate::app_presence::{apps, place::page_name, unread};
use coglet_proto::conversation::{DeviceAttribution, PresencePlace};
use iroh::EndpointId;
impl AppPresenceBackend {
    pub async fn set_runtime_apps(&self, apps: Vec<apps::RuntimeApp>) -> Result<()> {
        self.change_apps(|l| {
            l.ready.retain(|app| apps.contains(app));
            l.apps = apps;
        })
        .await
    }
    pub async fn runtime_app_ready(&self, app: &apps::RuntimeApp) -> Result<()> {
        self.change_apps(|l| {
            if l.apps.contains(app) && !l.ready.contains(app) {
                l.ready.push(app.clone());
            }
        })
        .await
    }
    pub async fn runtime_app_silent(&self, app: &apps::RuntimeApp) -> Result<()> {
        self.change_apps(|l| l.ready.retain(|a| a != app)).await
    }
    pub(in crate::app_presence) fn unconfirmed_app(&self) -> Option<apps::RuntimeApp> {
        let l = self.local.lock().unwrap();
        front_app(&l, &l.foreground)
            .filter(|a| !l.ready.contains(a))
            .cloned()
    }
    pub fn runtime_app_at(&self, seq: Option<u64>) -> Option<apps::RuntimeApp> {
        let l = self.local.lock().unwrap();
        let Some(seq) = seq else {
            return ready_front_app(&l).cloned();
        };
        let pinned = l.ring.iter().find(|(s, ..)| *s == seq)?.3.as_ref()?;
        front_app(&l, &pinned.app_claim.app_id)
            .filter(|a| l.ready.contains(a) && pinned == *a)
            .cloned()
    }
    pub(in crate::app_presence) fn runtime_app_listed(&self, app: &apps::RuntimeApp) -> bool {
        front_app(&self.local.lock().unwrap(), &app.app_claim.app_id) == Some(app)
    }
    pub(in crate::app_presence) fn runtime_app_valid(&self, app: &apps::RuntimeApp) -> bool {
        self.runtime_app_listed(app) && self.local.lock().unwrap().ready.contains(app)
    }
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
pub(super) fn ready_front_app(l: &Local) -> Option<&apps::RuntimeApp> {
    front_app(l, &l.foreground).filter(|a| super::focus(l).site.is_none() && l.ready.contains(a))
}
pub(super) fn front_app<'a>(l: &'a Local, bundle: &str) -> Option<&'a apps::RuntimeApp> {
    let local = l
        .domains
        .iter()
        .any(|(name, d)| name != "computer" && d.rules.iter().any(|r| r.app_bundle_id == bundle));
    apps::the_one(&l.apps, bundle).filter(|_| l.face_present && !local)
}
pub(super) fn place(app: &apps::RuntimeApp, host: EndpointId) -> PresencePlace {
    PresencePlace {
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
