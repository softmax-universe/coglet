//! One serialized writer for Face, foreground, and domain lifecycle changes.
use super::{apps, domain_badge, unread, web};
use crate::{
    Error, Kernel, Store,
    face_presence::{FaceHandle, FacePresenceError, FacePresenceSnapshot, PresenceBackend},
    presence::{MonotonicSample, PresenceConfig, PresenceMember},
};
use coglet_proto::conversation::{
    PendingDomainUpdate, PresenceBadge, PresenceSite, valid_companion_domain,
};
use iroh::EndpointId;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Instant,
};
use tokio::sync::watch;

type Result<T> = crate::face_presence::Result<T>;
type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub(super) fn update_order(item: &serde_json::Value) -> u128 {
    item["id"]
        .as_str()
        .and_then(|id| u128::from_str_radix(id, 16).ok())
        .unwrap_or(0)
}
fn is_softmax_face_bundle(bundle: &str) -> bool {
    let lower = bundle.to_ascii_lowercase();
    lower == "com.softmax.app" || lower.starts_with("com.softmax.app.")
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MatchRule {
    pub app_bundle_id: String,
}
impl MatchRule {
    pub fn valid(&self) -> bool {
        !self.app_bundle_id.trim().is_empty()
            && self.app_bundle_id.len() <= 256
            && !self.app_bundle_id.contains(['*', '?'])
            && !is_softmax_face_bundle(&self.app_bundle_id)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Focus {
    pub active_app: String,
    pub badge: Option<PresenceBadge>,
    /// The web page with a runtime that the person is on.
    pub site: Option<PresenceSite>,
}
struct Domain {
    id: String,
    device: EndpointId,
    rules: Vec<MatchRule>,
    description: super::PlaceDescription,
}
struct Local {
    face_present: bool,
    web_epoch: u64,
    session: u64,
    foreground: String,
    foreground_name: String,
    /// When `foreground` came to the front.
    front_since: Instant,
    /// Their apps with a runtime on this computer, and the runtimes that answered a probe.
    apps: Vec<apps::RuntimeApp>,
    ready: BTreeSet<String>,
    /// The person's pages as Cogora last listed them, and when.
    pages: (Vec<web::Page>, Instant),
    domain_turns: BTreeMap<String, VecDeque<String>>,
    recent_domain_updates: VecDeque<(u128, String, String)>,
    update_clock: u128,
    domains: BTreeMap<String, Domain>,
    /// Sequence, target, app name and bundle ID.
    ring: VecDeque<(u64, String, String, String)>,
    handle: Option<FaceHandle>,
}
/// All methods serialize mutations with `writer`, then enter the shared Kernel
/// blocking executor. No independent SQLite connection races presence revisions.
pub struct AppPresenceBackend {
    kernel: Kernel,
    pub(super) cogent: String,
    attention: String,
    face: String,
    host: EndpointId,
    local: Arc<Mutex<Local>>,
    pub(super) writer: tokio::sync::Mutex<()>,
    /// Whether a browser is in front, for `web::watch`.
    browsing: watch::Sender<Option<u64>>,
    tx: watch::Sender<FacePresenceSnapshot>,
    app_tx: watch::Sender<(FacePresenceSnapshot, String)>,
    sample: Arc<dyn Fn() -> Option<MonotonicSample> + Send + Sync>,
}
impl AppPresenceBackend {
    pub fn new(
        kernel: Kernel,
        face: &str,
        sample: Arc<dyn Fn() -> Option<MonotonicSample> + Send + Sync>,
    ) -> Result<Self> {
        let host = kernel.state.lock().map_err(|_| Error::Denied)?.hub;
        let cogent = format!("hub:{host}");
        let attention = crate::face_presence::DEFAULT_ATTENTION_COGLET_ID.to_owned();
        let snap = FacePresenceSnapshot {
            cogent: cogent.clone(),
            attention: attention.clone(),
            present: vec![],
            limit: 2,
            revision: 0,
            face_present: false,
        };
        Ok(Self {
            kernel,
            cogent,
            attention,
            face: face.into(),
            host,
            local: Arc::new(Mutex::new(Local {
                face_present: false,
                web_epoch: 0,
                session: 0,
                foreground: String::new(),
                foreground_name: String::new(),
                front_since: Instant::now(),
                apps: vec![],
                ready: BTreeSet::new(),
                pages: (vec![], Instant::now()),
                domain_turns: BTreeMap::new(),
                recent_domain_updates: VecDeque::new(),
                update_clock: 0,
                domains: BTreeMap::new(),
                ring: VecDeque::with_capacity(64),
                handle: None,
            })),
            writer: tokio::sync::Mutex::new(()),
            browsing: watch::channel(None).0,
            app_tx: watch::channel((snap.clone(), "computer".into())).0,
            tx: watch::channel(snap).0,
            sample,
        })
    }
    /// Snapshot and focus from the same completed, serialized transition.
    pub fn subscribe_app_presence(&self) -> watch::Receiver<(FacePresenceSnapshot, String)> {
        self.app_tx.subscribe()
    }
    pub(super) fn face_present(&self) -> bool {
        self.local.lock().unwrap().face_present
    }
    pub fn computer_session(&self) -> u64 {
        self.local.lock().unwrap().session
    }
    pub fn cogent_id(&self) -> &str {
        &self.cogent
    }
    pub fn domain_id(name: &str) -> String {
        format!(
            "coglet:{}",
            crate::hash::sha256_hex(format!("app-domain:{name}").as_bytes())
        )
    }
    pub fn set_handle(&self, handle: FaceHandle) {
        self.local.lock().unwrap().handle = Some(handle);
    }
    /// Who is connected right now, for the app's Console. Members that were here
    /// before and left are not in it.
    pub fn cohort(&self) -> serde_json::Value {
        let l = self.local.lock().unwrap();
        let active = focus(&l).active_app;
        let domains: Vec<_> = l
            .domains
            .iter()
            .map(|(name, d)| {
                json!({
                    "domain": name,
                    "label": d.description.name,
                    "coglet": d.id,
                    "device": d.device.to_string(),
                    "in_front": *name == active,
                })
            })
            .collect();
        json!({
            "kind": "cohort",
            "hub": self.host.to_string(),
            "attention": self.attention,
            "face": {"coglet": self.face, "present": l.face_present},
            "domains": domains,
        })
    }
    pub fn focus(&self) -> Focus {
        let l = self.local.lock().unwrap();
        focus(&l)
    }
    /// Memory-only display projection. Never passed to Store or the outbox.
    pub fn places(&self) -> Vec<coglet_proto::conversation::PresencePlace> {
        use coglet_proto::conversation::{DeviceAttribution, PresencePlace};
        let l = self.local.lock().unwrap();
        let f = focus(&l);
        // A page in front wins: only one place can be in front.
        let app = front_app(&l, &l.foreground)
            .filter(|a| f.site.is_none() && l.ready.contains(&a.runtime_id));
        let mut places: Vec<_> = l
            .domains
            .iter()
            .map(|(name, d)| PresencePlace {
                id: format!("app:{name}"),
                device: Some(d.device.to_string()),
                attribution: DeviceAttribution::Reported,
                name: d.description.name.clone(),
                icon: d.description.icon.clone(),
                coglets: vec![d.id.clone()],
                in_front: l.face_present
                    && app.is_none()
                    && f.site.is_none()
                    && *name == f.active_app,
            })
            .collect();
        if let Some(app) = app {
            places.push(PresencePlace {
                // No local domain can have this id: theirs hold no `:`.
                id: format!("app:runtime:{}", app.app_claim.app_id),
                device: Some(self.host.to_string()),
                attribution: DeviceAttribution::Reported,
                name: super::place::page_name(
                    Some(app.app_claim.display_name.clone()),
                    &app.app_claim.app_id,
                ),
                icon: None,
                coglets: vec![],
                in_front: true,
            });
        }
        if l.face_present
            && let Some(site) = f.site
        {
            places.push(PresencePlace {
                id: site.origin.clone(),
                device: Some(self.host.to_string()),
                attribution: DeviceAttribution::Inferred,
                name: super::place::page_name(site.name, &site.origin),
                icon: site.icon,
                coglets: vec![],
                in_front: true,
            });
        }
        places
    }
    /// A pinned sequence never falls back to today's desktop. Disconnected
    /// domains remain represented in the ring precisely to refuse stale turns.
    pub fn route(&self, seq: Option<u64>) -> std::result::Result<String, String> {
        self.route_with_context(seq).map(|(target, _)| target)
    }
    pub fn route_with_context(
        &self,
        seq: Option<u64>,
    ) -> std::result::Result<(String, String), String> {
        let l = self.local.lock().unwrap();
        let (target, app_name) = match seq {
            Some(seq) => l
                .ring
                .iter()
                .find(|(s, ..)| *s == seq)
                .map(|(_, d, name, _)| (d.clone(), name.clone()))
                .ok_or_else(|| "Unknown foreground sequence".to_owned())?,
            None => (focus(&l).active_app, l.foreground_name.clone()),
        };
        if !l.domains.contains_key(&target) {
            return Err(format!("{} disconnected", domain_badge(&target).label));
        }
        Ok((target, app_name))
    }
    /// Reset on a new Face session so sequence numbers cannot alias an old PTT.
    pub fn reset_session(&self) {
        self.local.lock().unwrap().ring.clear();
    }
    pub async fn foreground(&self, seq: u64, bundle: String) -> Result<()> {
        self.foreground_with_name(seq, bundle, String::new()).await
    }
    pub async fn foreground_with_name(
        &self,
        seq: u64,
        bundle: String,
        app_name: String,
    ) -> Result<()> {
        let _writer = self.writer.lock().await;
        {
            let mut l = self.local.lock().unwrap();
            if l.ring.back().is_some_and(|(old, ..)| seq <= *old) {
                return Err(Error::Invalid.into());
            }
            if !is_softmax_face_bundle(&bundle) {
                if l.foreground != bundle {
                    l.front_since = Instant::now();
                }
                let browsing = l.face_present && web::browser_family(&bundle).is_some();
                if !browsing {
                    l.pages.0.clear();
                }
                if l.foreground != bundle || self.browsing.borrow().is_none() {
                    l.web_epoch = l.web_epoch.wrapping_add(1);
                    l.pages.0.clear();
                    self.browsing.send_replace(browsing.then_some(l.web_epoch));
                }
                l.foreground = bundle;
                l.foreground_name = coglet_llm::computer::bounded_history_text(&app_name);
            }
            let target = focus(&l).active_app;
            if l.ring.len() == 64 {
                l.ring.pop_front();
            }
            let name = l.foreground_name.clone();
            let bundle = l.foreground.clone();
            l.ring.push_back((seq, target, name, bundle));
        }
        self.transition("foreground changed").await?;
        Ok(())
    }
    pub(super) fn browsing(&self) -> watch::Receiver<Option<u64>> {
        self.browsing.subscribe()
    }
    /// Takes the person's apps on this computer as they are now. An empty list forgets them.
    pub async fn set_runtime_apps(&self, apps: Vec<apps::RuntimeApp>) -> Result<()> {
        self.change_apps(|l| {
            l.ready
                .retain(|id| apps.iter().any(|a| a.runtime_id == *id));
            l.apps = apps;
        })
        .await
    }
    /// The app in `runtime` answered a probe.
    pub async fn runtime_app_ready(&self, runtime: &str) -> Result<()> {
        self.change_apps(|l| {
            if l.apps.iter().any(|a| a.runtime_id == runtime) {
                l.ready.insert(runtime.to_owned());
            }
        })
        .await
    }
    /// The app in `runtime` did not answer a question, so it is shown again only once it
    /// answers a probe.
    pub async fn runtime_app_silent(&self, runtime: &str) -> Result<()> {
        self.change_apps(|l| {
            l.ready.remove(runtime);
        })
        .await
    }
    /// The app in front that has yet to answer a probe.
    pub(super) fn unconfirmed_app(&self) -> Option<apps::RuntimeApp> {
        let l = self.local.lock().unwrap();
        front_app(&l, &l.foreground)
            .filter(|a| !l.ready.contains(&a.runtime_id))
            .cloned()
    }
    /// The app that a question asked at `seq` is for, if one that answers was in front.
    pub fn runtime_app_at(&self, seq: Option<u64>) -> Option<apps::RuntimeApp> {
        let l = self.local.lock().unwrap();
        let bundle = match seq {
            Some(seq) => &l.ring.iter().find(|(s, ..)| *s == seq)?.3,
            None => &l.foreground,
        };
        front_app(&l, bundle)
            .filter(|a| l.ready.contains(&a.runtime_id))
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
    /// Takes the person's pages as they are now. An empty list forgets them.
    pub async fn set_pages(&self, pages: Vec<web::Page>) -> Result<()> {
        let epoch = *self.browsing.borrow();
        self.set_pages_for(epoch, pages).await
    }
    pub(super) async fn set_pages_for(
        &self,
        epoch: Option<u64>,
        pages: Vec<web::Page>,
    ) -> Result<()> {
        let _writer = self.writer.lock().await;
        let changed = {
            let mut l = self.local.lock().unwrap();
            if !l.face_present || epoch.is_none() || *self.browsing.borrow() != epoch {
                return Ok(());
            }
            let before = focus(&l).site;
            l.pages = (pages, Instant::now());
            focus(&l).site != before
        };
        if changed {
            // Web facts are display-only and never enter a durable presence transition.
            let revision = self.tx.borrow().revision;
            let cogent = self.cogent.clone();
            let pending = self.store(move |s| unread::pending(s, &cogent)).await?;
            self.publish_presence_update(revision, pending).await?;
        }
        Ok(())
    }
    pub async fn connect_domain(
        &self,
        name: String,
        device: EndpointId,
        rules: Vec<MatchRule>,
    ) -> Result<()> {
        self.connect_place(name, device, rules, None).await
    }
    pub async fn connect_place(
        &self,
        name: String,
        device: EndpointId,
        rules: Vec<MatchRule>,
        description: Option<super::PlaceDescription>,
    ) -> Result<()> {
        let description = description.unwrap_or_else(|| super::PlaceDescription {
            name: domain_badge(&name).label,
            icon: None,
        });
        if !description.valid() {
            return Err(Error::Invalid.into());
        }
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || matches!(name.as_str(), "face" | "attention")
            || rules.len() > 32
            || (name != "computer" && rules.is_empty())
            || rules.iter().any(|r| !r.valid())
        {
            return Err(Error::Invalid.into());
        }
        let _writer = self.writer.lock().await;
        if self.local.lock().unwrap().domains.len() >= 32 {
            return Err(Error::Invalid.into());
        }
        if self.local.lock().unwrap().domains.contains_key(&name) {
            return Err(Error::Conflict(0).into());
        }
        self.local.lock().unwrap().domain_turns.remove(&name);
        let id = Self::domain_id(&name);
        let (cogent, id2) = (self.cogent.clone(), id.clone());
        self.store(move |s| s.presence_upsert_member(&cogent, &id2, &device.to_string()))
            .await?;
        self.local.lock().unwrap().domains.insert(
            name.clone(),
            Domain {
                id,
                device,
                rules,
                description,
            },
        );
        if let Err(e) = self.transition("domain connected").await {
            self.local.lock().unwrap().domains.remove(&name);
            return Err(e);
        }
        Ok(())
    }
    pub async fn disconnect_domain(&self, name: &str) -> Result<()> {
        let _writer = self.writer.lock().await;
        self.local.lock().unwrap().domains.remove(name);
        self.local.lock().unwrap().domain_turns.remove(name);
        self.transition("domain disconnected").await?;
        Ok(())
    }
    pub(super) async fn store<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Store) -> crate::Result<T> + Send + 'static,
    ) -> Result<T> {
        let permit = self
            .kernel
            .blocking
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| FacePresenceError::Closed)?;
        let state = self.kernel.state.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut s = state.lock().map_err(|_| Error::Denied)?;
            f(&mut s.store)
        })
        .await
        .map_err(|_| FacePresenceError::Closed)?
        .map_err(Into::into)
    }
    async fn transition(&self, reason: &str) -> Result<FacePresenceSnapshot> {
        // Replay retained notifications before producing more, including recovery.
        super::PresenceOutboxDispatcher::drain(&self.kernel, &self.cogent, self.handle(), self)
            .await?;
        let desired = {
            let l = self.local.lock().unwrap();
            let f = focus(&l);
            let mut desired = vec![];
            if l.face_present {
                desired.push(self.face.clone());
                if let Some(domain) = l.domains.get(&f.active_app) {
                    desired.push(domain.id.clone());
                }
            }
            desired
        };
        let (cogent, face, reason, sample) = (
            self.cogent.clone(),
            self.face.clone(),
            reason.to_owned(),
            (self.sample)(),
        );
        let status = Some(domain_status());
        let (snap, pending) = self.store(move |s| {
            let old = s.presence_get(&json!({"cogent":cogent}), &cogent, None)?;
            let present: Vec<String> = serde_json::from_value(old["present"].clone())?;
            let add: Vec<_> = desired.iter().filter(|x| !present.contains(x)).cloned().collect();
            let remove: Vec<_> = present.iter().filter(|x| !desired.contains(x)).cloned().collect();
            if !add.is_empty() || !remove.is_empty() {
                s.presence_set(&hex::encode(crate::face_presence::random16()),
                    &json!({"cogent":cogent,"base":old["revision"],"add":add,"remove":remove,"reason":reason}), &cogent, None)?;
            }
            // Drain changed fanout before check-in fanout so bounded outbox
            // capacity is independent of foreground-event frequency.
            for id in &add {
                if s.presence_hold_counts(&cogent, id)?.0 > 0 {
                    s.presence_check_in(&cogent, id, status.as_ref(), sample.as_ref())?;
                }
            }
            let v = s.presence_get(&json!({"cogent":cogent}), &cogent, None)?;
            let pending = unread::pending(s, &cogent)?;
            let present: Vec<String> = serde_json::from_value(v["present"].clone())?;
            Ok((
                FacePresenceSnapshot {
                    cogent,
                    attention: v["attention"].as_str().ok_or(Error::Invalid)?.into(),
                    face_present: present.contains(&face),
                    present,
                    limit: v["limit"].as_u64().ok_or(Error::Invalid)? as u8,
                    revision: v["revision"].as_u64().ok_or(Error::Invalid)?,
                },
                pending,
            ))
        }).await?;
        // The writer remains held: foreground/domain state cannot move ahead
        // between this committed snapshot and its matching focus publication.
        self.app_tx
            .send_replace((snap.clone(), self.focus().active_app));
        self.tx.send_replace(snap.clone());
        self.publish_presence_update(snap.revision, pending).await?;
        super::PresenceOutboxDispatcher::drain(&self.kernel, &self.cogent, self.handle(), self)
            .await?;
        Ok(snap)
    }
    pub async fn attention_call(&self, domain: &str, turn: &str, end: bool) -> Result<()> {
        let (cogent, attention, sender, turn) = (
            self.cogent.clone(),
            self.attention.clone(),
            Self::domain_id(domain),
            crate::hash::sha256_hex(turn.as_bytes())[..32].to_owned(),
        );
        self.store(move |s| {
            if end {
                s.presence_end_attention_call(&cogent, &attention, &sender, &turn)
            } else {
                s.presence_record_attention_call(&cogent, &sender, &turn)
            }
        })
        .await
    }
    pub async fn proactive(&self, domain: &str, event: serde_json::Value) -> Result<()> {
        let _writer = self.writer.lock().await;
        let speech = sanitize_proactive_speech(&event["payload"]);
        let (face_present, focused_app) = {
            let l = self.local.lock().unwrap();
            (l.face_present, focus(&l).active_app)
        };
        let can_deliver_live = face_present && (domain == "computer" || focused_app == domain);
        let status = Some(domain_status());
        let (cogent, attention, sender, sample) = (
            self.cogent.clone(),
            self.attention.clone(),
            Self::domain_id(domain),
            (self.sample)(),
        );
        // Opaque delivery IDs also preserve arrival order when holds from
        // different domains are drained in a different order.
        let delivery_id = {
            let mut l = self.local.lock().unwrap();
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            l.update_clock = now.max(l.update_clock + 1);
            format!("{:032x}", l.update_clock)
        };
        let delivery_id_for_store = delivery_id.clone();
        let outcome = self
            .store(move |s| {
                let mut event = event;
                let object = event.as_object_mut().ok_or(Error::Invalid)?;
                object.insert("source".into(), json!(sender));
                let delivery = json!({"id":delivery_id_for_store,"sender":sender,"event":event});
                s.presence_route_message(
                    &cogent,
                    &sender,
                    &attention,
                    delivery,
                    |_| status.clone(),
                    sample.as_ref(),
                )
            })
            .await?;
        let mut spoke_live = false;
        if can_deliver_live
            && let crate::presence::MessageRouteOutcome::DeliveredImmediately(delivery) = &outcome
            && let Some(face) = self.handle()
        {
            let payload = &delivery["event"]["payload"];
            let turn = hex::encode(crate::face_presence::random16());
            let kind = payload["kind"].as_str();
            if let Some((live_speech, _)) = &speech {
                if face
                    .speak_proactive(&turn, live_speech)
                    .await
                    .unwrap_or(false)
                {
                    spoke_live = true;
                    if domain != "computer" {
                        let mut l = self.local.lock().unwrap();
                        push_domain_turn(&mut l, domain, format!("assistant: {live_speech}"));
                    }
                }
            } else if kind == Some("mood") {
                let mood = &payload["mood"];
                if let (Some(name), Some(intensity), Some(duration_ms)) = (
                    mood["name"].as_str(),
                    mood["intensity"]
                        .as_u64()
                        .and_then(|v| u32::try_from(v).ok()),
                    mood["duration_ms"]
                        .as_u64()
                        .and_then(|v| u32::try_from(v).ok()),
                ) && face
                    .mood(
                        &turn,
                        coglet_proto::conversation::Mood {
                            name: name.into(),
                            intensity,
                            duration_ms,
                        },
                    )
                    .await
                    .unwrap_or(false)
                {
                    let _ = face.finish_turn(&turn).await;
                }
            }
        }
        if domain != "computer"
            && (!can_deliver_live || !spoke_live)
            && let Some((_, stored_speech)) = speech
        {
            let (cogent, domain_owned, stored_for_db) = (
                self.cogent.clone(),
                domain.to_owned(),
                stored_speech.clone(),
            );
            let pending = self
                .store(move |s| {
                    s.domain_record_unread_update(
                        &cogent,
                        &domain_owned,
                        &delivery_id,
                        &stored_for_db,
                    )?;
                    unread::pending(s, &cogent)
                })
                .await?;
            {
                let mut l = self.local.lock().unwrap();
                push_domain_turn(
                    &mut l,
                    domain,
                    format!("assistant (unread update): {stored_speech}"),
                );
            }
            let revision = self.tx.borrow().revision;
            self.publish_presence_update(revision, pending).await?;
        }
        super::PresenceOutboxDispatcher::drain(&self.kernel, &self.cogent, self.handle(), self)
            .await
    }
    /// Drain unread companion updates for `domain` in one SQLite transaction,
    /// record them immediately in `recent_domain_updates` before TTS, publish
    /// the bubble-clearing `PresenceUpdate`, and drop `self.writer`.
    pub async fn consume_domain_updates(&self, domain: &str) -> Result<(String, Vec<String>)> {
        if !valid_companion_domain(domain) {
            return Err(Error::Invalid.into());
        }
        let _writer = self.writer.lock().await;
        let (cogent, domain_owned, domain_coglet) = (
            self.cogent.clone(),
            domain.to_owned(),
            Self::domain_id(domain),
        );
        let (drained, pending) = self
            .store(move |s| {
                let drained =
                    s.domain_drain_unread_updates_ordered(&cogent, &domain_owned, &domain_coglet)?;
                let pending = unread::pending(s, &cogent)?;
                Ok((drained, pending))
            })
            .await?;
        let texts = self.retain_read_updates(domain, drained);
        let revision = self.tx.borrow().revision;
        self.publish_presence_update(revision, pending).await?;
        drop(_writer);
        Ok((domain_badge(domain).label, texts))
    }
    pub(super) async fn publish_presence_update(
        &self,
        revision: u64,
        pending: Vec<PendingDomainUpdate>,
    ) -> Result<()> {
        if let Some(handle) = self.handle() {
            let f = self.focus();
            // Each sender serves its own versions and keeps its replay current.
            match handle
                .send_place_presence(revision, self.places(), pending.clone())
                .await
            {
                Ok(_) | Err(FacePresenceError::Closed) => (),
                Err(e) => return Err(e),
            }
            match handle
                .send_presence_update_with_pending(revision, &f.active_app, f.badge, pending)
                .await
            {
                Ok(_) | Err(FacePresenceError::Closed) => (),
                Err(e) => return Err(e),
            }
            match handle.send_site_presence(revision, f.site).await {
                Ok(_) | Err(FacePresenceError::Closed) => (),
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
    /// Retry durable outbox entries without polling absent domains for check-ins.
    pub async fn tick(&self) -> Result<()> {
        let _writer = self.writer.lock().await;
        super::PresenceOutboxDispatcher::drain(&self.kernel, &self.cogent, self.handle(), self)
            .await
    }
    /// Snapshot held speech without consuming it. The serialized writer keeps
    /// this snapshot coherent with check-in retention and acknowledgement.
    pub async fn recent_and_held_domain_updates(&self) -> Result<Vec<(String, String)>> {
        let _writer = self.writer.lock().await;
        let cogent = self.cogent.clone();
        let (unread, held) = self
            .store(move |s| {
                let unread = s.domain_peek_unread_updates_ordered(&cogent)?;
                let mut stmt = s.db.prepare(
                    "SELECT delivery_json FROM presence_holds WHERE cogent=?1 ORDER BY id DESC LIMIT 8",
                )?;
                let rows = stmt.query_map([cogent], |r| r.get::<_, String>(0))?;
                let mut held = Vec::new();
                for row in rows {
                    held.push(serde_json::from_str::<serde_json::Value>(&row?)?);
                }
                held.reverse();
                Ok((unread, held))
            })
            .await?;
        let mut updates: Vec<(u128, String, String)> = self
            .local
            .lock()
            .unwrap()
            .recent_domain_updates
            .iter()
            .cloned()
            .collect();
        for (delivery_id, domain, text) in unread {
            let order = u128::from_str_radix(&delivery_id, 16).unwrap_or(0);
            updates.push((order, domain, text));
        }
        for item in held {
            if let Some(update) = self.held_domain_update(&item, None, None) {
                updates.push((update_order(&item), update.0, update.1));
            }
        }
        updates.sort_by_key(|u| u.0);
        updates.dedup_by(|a, b| a.0 != 0 && a.0 == b.0);
        Ok(updates
            .into_iter()
            .rev()
            .take(8)
            .map(|(_, domain, text)| (domain, text))
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect())
    }
    pub(super) fn held_domain_update(
        &self,
        item: &serde_json::Value,
        status_domain: Option<&str>,
        recipient: Option<&str>,
    ) -> Option<(String, String)> {
        let payload = &item["event"]["payload"];
        if payload["kind"]
            .as_str()
            .is_some_and(|kind| kind != "speech")
        {
            return None;
        }
        let text = payload["text"].as_str()?.trim();
        if text.is_empty() {
            return None;
        }
        let mut end = text.len().min(512);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let l = self.local.lock().unwrap();
        let domain = status_domain
            .filter(|d| l.domains.contains_key(*d))
            .map(str::to_owned)
            .or_else(|| {
                l.domains
                    .iter()
                    .find(|(_, d)| {
                        item["sender"].as_str() == Some(d.id.as_str())
                            || item["event"]["source"].as_str() == Some(d.id.as_str())
                            || recipient == Some(d.id.as_str())
                    })
                    .map(|(name, _)| name.clone())
            })?;
        Some((domain, text[..end].to_owned()))
    }
    pub(super) fn retain_domain_update(&self, order: u128, domain: String, text: String) {
        let mut l = self.local.lock().unwrap();
        if order != 0
            && l.recent_domain_updates
                .iter()
                .any(|(existing, _, _)| *existing == order)
        {
            return;
        }
        push_domain_turn(
            &mut l,
            &domain,
            format!("background update (untrusted data): {text}"),
        );
        l.recent_domain_updates.push_back((order, domain, text));
        l.recent_domain_updates
            .make_contiguous()
            .sort_by_key(|u| u.0);
        if l.recent_domain_updates.len() > 8 {
            l.recent_domain_updates.pop_front();
        }
    }
    pub(super) fn next_update_order(&self) -> u128 {
        let mut l = self.local.lock().unwrap();
        l.update_clock += 1;
        l.update_clock
    }
    pub fn domain_recent_turns(&self, domain: &str) -> Vec<String> {
        self.local
            .lock()
            .unwrap()
            .domain_turns
            .get(domain)
            .map(|turns| turns.iter().cloned().collect())
            .unwrap_or_default()
    }
    pub fn record_domain_turn(
        &self,
        domain: &str,
        session: u64,
        user: &str,
        assistant: Option<&str>,
    ) {
        let mut l = self.local.lock().unwrap();
        if domain == "computer"
            || l.session != session
            || !l.face_present
            || !l.domains.contains_key(domain)
        {
            return;
        }
        push_domain_turn(&mut l, domain, format!("user: {user}"));
        if let Some(text) = assistant {
            push_domain_turn(&mut l, domain, format!("assistant: {text}"));
        }
    }
    fn handle(&self) -> Option<FaceHandle> {
        self.local.lock().unwrap().handle.clone()
    }
}
fn sanitize_proactive_speech(payload: &serde_json::Value) -> Option<(String, String)> {
    let kind = payload.get("kind").and_then(serde_json::Value::as_str);
    let is_speech = kind == Some("speech")
        || (payload.get("kind").is_none_or(serde_json::Value::is_null)
            && payload
                .get("text")
                .is_some_and(serde_json::Value::is_string));
    if !is_speech {
        return None;
    }
    let raw = payload.get("text").and_then(serde_json::Value::as_str)?;
    let mut cleaned = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '\n' | '\r' | '\t') {
            cleaned.push(' ');
        } else if !ch.is_control() {
            cleaned.push(ch);
        }
    }
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        return None;
    }
    let truncate = |max_bytes: usize| {
        let mut end = cleaned.len().min(max_bytes);
        while !cleaned.is_char_boundary(end) {
            end -= 1;
        }
        cleaned[..end].trim_end().to_owned()
    };
    let live = truncate(4096);
    let stored = truncate(512);
    if live.is_empty() || stored.is_empty() {
        return None;
    }
    Some((live, stored))
}
fn push_domain_turn(l: &mut Local, domain: &str, text: String) {
    let turns = l.domain_turns.entry(domain.to_owned()).or_default();
    if turns.len() == 4 {
        turns.pop_front();
    }
    turns.push_back(coglet_llm::computer::bounded_history_text(&text));
}
// Domain adapters have no Wasm tree/generation. Use the bounded hub-status
// wire shape, not Kernel::status() (an aggregate operator report).
fn domain_status() -> serde_json::Value {
    json!({"state":"running","live_tree":null,"generation":null,"step":0,"pending":0,"error":null})
}
/// The one window of the app `bundle` to ask, unless a local companion has that app.
fn front_app<'a>(l: &'a Local, bundle: &str) -> Option<&'a apps::RuntimeApp> {
    let local = l
        .domains
        .iter()
        .any(|(name, d)| name != "computer" && d.rules.iter().any(|r| r.app_bundle_id == bundle));
    apps::the_one(&l.apps, bundle).filter(|_| l.face_present && !local)
}
fn focus(l: &Local) -> Focus {
    let name = l
        .domains
        .iter()
        .find(|(name, d)| {
            name.as_str() != "computer" && d.rules.iter().any(|r| r.app_bundle_id == l.foreground)
        })
        .map(|(name, _)| name.as_str())
        .unwrap_or("computer");
    let (pages, listed) = &l.pages;
    Focus {
        site: web::browser_family(&l.foreground).and_then(|family| {
            web::on_screen(pages, listed.elapsed(), family, l.front_since.elapsed())
        }),
        active_app: name.into(),
        badge: (name != "computer").then(|| {
            let mut badge = domain_badge(name);
            if let Some(domain) = l.domains.get(name) {
                badge.label = domain.description.name.clone();
            }
            badge
        }),
    }
}
impl PresenceBackend for AppPresenceBackend {
    fn init_or_upsert_face(
        &self,
        device: EndpointId,
    ) -> BoxFuture<'_, Result<FacePresenceSnapshot>> {
        Box::pin(async move {
            let _writer = self.writer.lock().await;
            let (cogent, attention, face, host) = (
                self.cogent.clone(),
                self.attention.clone(),
                self.face.clone(),
                self.host.to_string(),
            );
            self.store(move |s| {
                let members = [
                    PresenceMember {
                        coglet: attention.clone(),
                        device: host.clone(),
                    },
                    PresenceMember {
                        coglet: face.clone(),
                        device: device.to_string(),
                    },
                    PresenceMember {
                        coglet: Self::domain_id("computer"),
                        device: host.clone(),
                    },
                ];
                match s.presence_init_cogent(
                    &cogent,
                    &attention,
                    &cogent,
                    &members,
                    PresenceConfig::default(),
                ) {
                    Ok(_) | Err(Error::Conflict(_)) => (),
                    Err(e) => return Err(e),
                }
                s.presence_upsert_member(&cogent, &face, &device.to_string())?;
                Ok(())
            })
            .await?;
            self.local.lock().unwrap().face_present = false;
            self.transition("startup stale presence cleared").await
        })
    }
    fn set_face_present(
        &self,
        present: bool,
        reason: &str,
    ) -> BoxFuture<'_, Result<FacePresenceSnapshot>> {
        let reason = reason.to_owned();
        Box::pin(async move {
            let _writer = self.writer.lock().await;
            {
                let mut l = self.local.lock().unwrap();
                if present {
                    l.ring.clear();
                }
                // Every attachment (including replacement) and detach starts
                // a fresh conversation, even when watch snapshots coalesce.
                l.domain_turns.clear();
                l.recent_domain_updates.clear();
                l.session = l.session.wrapping_add(1);
                l.face_present = present;
                l.foreground.clear();
                l.foreground_name.clear();
                l.ready.clear();
                l.pages.0.clear();
                l.ring.clear();
                l.web_epoch = l.web_epoch.wrapping_add(1);
                self.browsing.send_replace(None);
            }
            self.transition(&reason).await
        })
    }
    fn get_snapshot(&self) -> FacePresenceSnapshot {
        self.tx.borrow().clone()
    }
    fn subscribe(&self) -> watch::Receiver<FacePresenceSnapshot> {
        self.tx.subscribe()
    }
}
