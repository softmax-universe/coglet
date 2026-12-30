//! Durable presence backends: standalone `Store` and shared `Kernel`.
use super::{
    BoxFuture, DEFAULT_ATTENTION_COGLET_ID, FacePresenceError, FacePresenceSnapshot,
    PresenceBackend, Result, random16,
};
use crate::{Error, Kernel, Store, presence::PresenceConfig, presence::PresenceMember};
use iroh::EndpointId;
use serde_json::json;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;

/// Store-level logic shared by both backends; always runs inside a blocking task.
struct Core {
    cogent: String,
    attention: String,
    face: String,
    drain_local_outbox: bool,
    tx: watch::Sender<FacePresenceSnapshot>,
}
impl Core {
    fn new(cogent: String, face: String, drain_local_outbox: bool) -> Self {
        let attention = DEFAULT_ATTENTION_COGLET_ID.to_owned();
        let initial = FacePresenceSnapshot {
            cogent: cogent.clone(),
            attention: attention.clone(),
            present: Vec::new(),
            limit: 0,
            revision: 0,
            face_present: false,
        };
        Self {
            cogent,
            attention,
            face,
            drain_local_outbox,
            tx: watch::channel(initial).0,
        }
    }
    fn read(&self, store: &Store) -> std::result::Result<FacePresenceSnapshot, Error> {
        let v = store.presence_get(&json!({"cogent": self.cogent}), &self.cogent, None)?;
        let present: Vec<String> = v["present"]
            .as_array()
            .ok_or(Error::Invalid)?
            .iter()
            .filter_map(|x| x.as_str().map(str::to_owned))
            .collect();
        Ok(FacePresenceSnapshot {
            cogent: self.cogent.clone(),
            attention: v["attention"].as_str().ok_or(Error::Invalid)?.to_owned(),
            face_present: present.contains(&self.face),
            present,
            limit: u8::try_from(v["limit"].as_u64().ok_or(Error::Invalid)?)
                .map_err(|_| Error::Invalid)?,
            revision: v["revision"].as_u64().ok_or(Error::Invalid)?,
        })
    }
    fn drain(&self, store: &mut Store) -> std::result::Result<(), Error> {
        if self.drain_local_outbox {
            for entry in store.presence_pending_outbox(&self.cogent)? {
                store.presence_ack_outbox(&entry.id)?;
            }
        }
        Ok(())
    }
    fn init(
        &self,
        store: &mut Store,
        device: EndpointId,
    ) -> std::result::Result<FacePresenceSnapshot, Error> {
        let device = device.to_string();
        let members = [
            PresenceMember {
                coglet: self.attention.clone(),
                device: store_device_of_attention(&self.cogent),
            },
            PresenceMember {
                coglet: self.face.clone(),
                device: device.clone(),
            },
        ];
        match store.presence_init_cogent(
            &self.cogent,
            &self.attention,
            &self.cogent,
            &members,
            PresenceConfig::default(),
        ) {
            Ok(_) => {}
            Err(Error::Conflict(_)) => {
                store.presence_upsert_member(&self.cogent, &self.face, &device)?;
                store.presence_grant(&self.cogent, &self.cogent, None, "presence.get")?;
                store.presence_grant(&self.cogent, &self.cogent, None, "presence.set")?;
            }
            Err(e) => return Err(e),
        }
        self.drain(store)?;
        // No live session exists yet: a leftover entry is stale.
        if self.read(store)?.face_present {
            return self.transition(store, false, "stale face cleared");
        }
        let snap = self.read(store)?;
        self.tx.send_replace(snap.clone());
        Ok(snap)
    }
    fn transition(
        &self,
        store: &mut Store,
        present: bool,
        reason: &str,
    ) -> std::result::Result<FacePresenceSnapshot, Error> {
        self.drain(store)?;
        let mut last = Error::Invalid;
        for _ in 0..4 {
            let current = self.read(store)?;
            if current.face_present == present {
                self.tx.send_replace(current.clone());
                return Ok(current);
            }
            let (add, remove) = if present {
                (vec![self.face.clone()], vec![])
            } else {
                (vec![], vec![self.face.clone()])
            };
            let correlation = hex::encode(random16());
            match store.presence_set(
                &correlation,
                &json!({"cogent": self.cogent, "base": current.revision,
                        "add": add, "remove": remove, "reason": reason}),
                &self.cogent,
                None,
            ) {
                Ok(_) => {
                    self.drain(store)?;
                    let snap = self.read(store)?;
                    self.tx.send_replace(snap.clone());
                    return Ok(snap);
                }
                Err(e @ Error::Conflict(_)) => last = e,
                Err(e) => return Err(e),
            }
        }
        Err(last)
    }
}
/// Standalone hosts own the attention coglet's device identity: itself.
fn store_device_of_attention(cogent: &str) -> String {
    cogent.trim_start_matches("hub:").to_owned()
}

/// Standalone `Store` backend: no router outbox dispatcher exists, so every
/// transition drains and acknowledges its own local outbox.
pub struct StorePresenceBackend {
    core: Arc<Core>,
    store: Arc<Mutex<Store>>,
}
impl StorePresenceBackend {
    pub fn new(store: Store, host: EndpointId, face_coglet: &str) -> Self {
        Self {
            core: Arc::new(Core::new(
                format!("hub:{host}"),
                face_coglet.to_owned(),
                true,
            )),
            store: Arc::new(Mutex::new(store)),
        }
    }
}
impl PresenceBackend for StorePresenceBackend {
    fn init_or_upsert_face(
        &self,
        paired_device: EndpointId,
    ) -> BoxFuture<'_, Result<FacePresenceSnapshot>> {
        let (core, store) = (self.core.clone(), self.store.clone());
        Box::pin(async move {
            blocking(move || {
                let mut s = store.lock().map_err(|_| Error::Denied)?;
                core.init(&mut s, paired_device)
            })
            .await
        })
    }
    fn set_face_present(
        &self,
        present: bool,
        reason: &str,
    ) -> BoxFuture<'_, Result<FacePresenceSnapshot>> {
        let (core, store, reason) = (self.core.clone(), self.store.clone(), reason.to_owned());
        Box::pin(async move {
            blocking(move || {
                let mut s = store.lock().map_err(|_| Error::Denied)?;
                core.transition(&mut s, present, &reason)
            })
            .await
        })
    }
    fn get_snapshot(&self) -> FacePresenceSnapshot {
        self.core.tx.borrow().clone()
    }
    fn subscribe(&self) -> watch::Receiver<FacePresenceSnapshot> {
        self.core.tx.subscribe()
    }
}

/// Shared `Kernel` backend: leaves `presence_outbox` for the router's dispatcher so
/// `presence.check_in`, `presence.request` and remote `presence.changed` still flow.
#[deprecated(note = "use AppPresenceBackend for shared Kernel presence")]
pub struct KernelPresenceBackend {
    core: Arc<Core>,
    kernel: Kernel,
}
#[allow(deprecated)]
impl KernelPresenceBackend {
    pub fn new(kernel: Kernel, face_coglet: &str) -> Result<Self> {
        let hub = kernel
            .state
            .lock()
            .map_err(|_| FacePresenceError::Presence(Error::Denied))?
            .hub;
        Ok(Self {
            core: Arc::new(Core::new(
                format!("hub:{hub}"),
                face_coglet.to_owned(),
                false,
            )),
            kernel,
        })
    }
    pub fn cogent_id(&self) -> &str {
        &self.core.cogent
    }
    async fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Core, &mut Store) -> std::result::Result<T, Error> + Send + 'static,
    ) -> Result<T> {
        let permit = self
            .kernel
            .blocking
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| FacePresenceError::Closed)?;
        let (core, state) = (self.core.clone(), self.kernel.state.clone());
        blocking(move || {
            let _permit = permit;
            let mut s = state.lock().map_err(|_| Error::Denied)?;
            f(&core, &mut s.store)
        })
        .await
    }
}
#[allow(deprecated)]
impl PresenceBackend for KernelPresenceBackend {
    fn init_or_upsert_face(
        &self,
        paired_device: EndpointId,
    ) -> BoxFuture<'_, Result<FacePresenceSnapshot>> {
        Box::pin(self.run(move |c, s| c.init(s, paired_device)))
    }
    fn set_face_present(
        &self,
        present: bool,
        reason: &str,
    ) -> BoxFuture<'_, Result<FacePresenceSnapshot>> {
        let reason = reason.to_owned();
        Box::pin(self.run(move |c, s| c.transition(s, present, &reason)))
    }
    fn get_snapshot(&self) -> FacePresenceSnapshot {
        self.core.tx.borrow().clone()
    }
    fn subscribe(&self) -> watch::Receiver<FacePresenceSnapshot> {
        self.core.tx.subscribe()
    }
}
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> std::result::Result<T, Error> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| FacePresenceError::Closed)?
        .map_err(Into::into)
}
