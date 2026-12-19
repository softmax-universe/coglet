//! Platform `Face` Presence: the paired device's live conversation stream is a
//! durable `presence` member, and the hub can speak to it proactively (streamed
//! 24 kHz PCM neural TTS on conversation v2, text replies on v1).
//!
//! Layers: [`PresenceBackend`] (durable `Store`/`Kernel` transitions, all blocking
//! SQLite work off the async workers) -> [`FacePresenceService`] (one pinned device,
//! generation-fenced sessions) -> [`FacePresenceHost`] (standalone loopback QUIC
//! endpoint). A `Kernel` host mounts `conversation::ALPN` on its own endpoint and
//! calls [`FacePresenceService::serve_connection`].
use crate::{Error, Kernel, Store, presence::PresenceConfig, presence::PresenceMember};
use coglet_llm::pcm_synthesizer::{PcmSynthesizer, PcmSynthesizerConfig};
use coglet_proto::conversation::{
    self, Message, Mood, Source, VERSION_V2, conversation_transport_config, encode_base64,
};
use iroh::{
    Endpoint, EndpointId, SecretKey,
    endpoint::{Connection, presets},
};
use serde_json::json;
use std::{
    collections::HashMap,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{broadcast, mpsc, watch};

pub const DEFAULT_ATTENTION_COGLET_ID: &str =
    "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub const DEFAULT_FACE_COGLET_ID: &str =
    "coglet:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

const COALESCE_MIN: usize = 2400;
const COALESCE_MAX: usize = 4800;
const COALESCE_PAUSE: Duration = Duration::from_millis(20);
const PROBE_REJECTION_WINDOW: Duration = Duration::from_millis(150);

#[derive(Debug, thiserror::Error)]
pub enum FacePresenceError {
    #[error("face not present")]
    NotPresent,
    #[error("busy")]
    Busy,
    #[error("presence: {0}")]
    Presence(#[from] Error),
    #[error("face stream closed")]
    Closed,
    #[error("speech failed: {0}")]
    Speech(String),
    #[error("setup: {0}")]
    Setup(String),
}
pub type Result<T> = std::result::Result<T, FacePresenceError>;
type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FacePresenceSnapshot {
    pub cogent: String,
    pub attention: String,
    pub present: Vec<String>,
    pub limit: u8,
    pub revision: u64,
    pub face_present: bool,
}

/// How a host reaches the paired `Face`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FacePairing {
    pub hub: String,
    pub device: String,
    pub addresses: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FaceProbeReceipt {
    pub turn_id: String,
    pub presence_revision: u64,
    pub negotiated_version: u32,
    pub audio_frames: u32,
    pub pcm_bytes: usize,
    pub fallback_text: bool,
}

/// Events from the device for the host runtime.
#[derive(Clone, Debug, PartialEq)]
pub enum FaceInbound {
    Turn {
        turn_id: String,
        text: String,
        source: Source,
    },
    Cancel {
        turn_id: String,
    },
}

/// Durable presence transitions. Implementations never block async workers.
pub trait PresenceBackend: Send + Sync {
    fn init_or_upsert_face(
        &self,
        paired_device: EndpointId,
    ) -> BoxFuture<'_, Result<FacePresenceSnapshot>>;
    fn set_face_present(
        &self,
        present: bool,
        reason: &str,
    ) -> BoxFuture<'_, Result<FacePresenceSnapshot>>;
    /// Lock-free read of the last published snapshot.
    fn get_snapshot(&self) -> FacePresenceSnapshot;
    fn is_face_present(&self) -> bool {
        self.get_snapshot().face_present
    }
    fn subscribe(&self) -> watch::Receiver<FacePresenceSnapshot>;
}

fn random16() -> [u8; 16] {
    let mut out = [0u8; 16];
    out.copy_from_slice(&SecretKey::generate().to_bytes()[..16]);
    out
}
fn uuid_v4() -> String {
    let mut b = random16();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex::encode(b);
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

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
            core: Arc::new(Core::new(format!("hub:{host}"), face_coglet.to_owned(), true)),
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
pub struct KernelPresenceBackend {
    core: Arc<Core>,
    kernel: Kernel,
}
impl KernelPresenceBackend {
    pub fn new(kernel: Kernel, face_coglet: &str) -> Result<Self> {
        let hub = kernel
            .state
            .lock()
            .map_err(|_| FacePresenceError::Presence(Error::Denied))?
            .hub;
        Ok(Self {
            core: Arc::new(Core::new(format!("hub:{hub}"), face_coglet.to_owned(), false)),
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

/// Platform TTS wiring. `secrets` is resolved on a blocking thread.
#[derive(Clone)]
pub struct FaceTts {
    pub synthesizer: Arc<PcmSynthesizer>,
    pub secrets: Arc<dyn Fn(&str) -> coglet_llm::Result<String> + Send + Sync>,
}
impl FaceTts {
    pub fn new(
        config: PcmSynthesizerConfig,
        secrets: Arc<dyn Fn(&str) -> coglet_llm::Result<String> + Send + Sync>,
    ) -> Result<Self> {
        Ok(Self {
            synthesizer: Arc::new(
                PcmSynthesizer::new(config).map_err(|e| FacePresenceError::Setup(e))?,
            ),
            secrets,
        })
    }
}

struct Session {
    generation: u64,
    version: u32,
    writer: mpsc::Sender<Message>,
    connection: Connection,
}
struct Turn {
    cancel: watch::Sender<bool>,
    next_chunk: u32,
    chunks_emitted: u32,
    mood_emitted: bool,
}
struct Shared {
    backend: Arc<dyn PresenceBackend>,
    device: EndpointId,
    pairing: FacePairing,
    tts: Option<FaceTts>,
    session: Mutex<Option<Session>>,
    generation: AtomicU64,
    transition: tokio::sync::Mutex<()>,
    turns: Mutex<HashMap<String, Turn>>,
    inbound: mpsc::Sender<FaceInbound>,
    changed: broadcast::Sender<FacePresenceSnapshot>,
}

/// Serves exactly one pinned device on any caller-owned endpoint.
#[derive(Clone)]
pub struct FacePresenceService {
    shared: Arc<Shared>,
}
/// Cheap handle for the host runtime.
#[derive(Clone)]
pub struct FaceHandle {
    shared: Arc<Shared>,
}

impl FacePresenceService {
    /// Provision the durable members/grants and clear any stale `face_present`.
    pub async fn start(
        backend: Arc<dyn PresenceBackend>,
        paired_device: EndpointId,
        pairing: FacePairing,
        tts: Option<FaceTts>,
    ) -> Result<(Self, mpsc::Receiver<FaceInbound>)> {
        backend.init_or_upsert_face(paired_device).await?;
        let (inbound, rx) = mpsc::channel(32);
        let service = Self {
            shared: Arc::new(Shared {
                backend,
                device: paired_device,
                pairing,
                tts,
                session: Mutex::new(None),
                generation: AtomicU64::new(0),
                transition: tokio::sync::Mutex::new(()),
                turns: Mutex::new(HashMap::new()),
                inbound,
                changed: broadcast::channel(16).0,
            }),
        };
        Ok((service, rx))
    }
    pub fn handle(&self) -> FaceHandle {
        FaceHandle {
            shared: self.shared.clone(),
        }
    }
    /// `presence.changed`-style snapshots for local subscribers.
    pub fn subscribe(&self) -> broadcast::Receiver<FacePresenceSnapshot> {
        self.shared.changed.subscribe()
    }

    /// Run one authenticated conversation connection until it ends.
    pub async fn serve_connection(&self, connection: Connection) {
        let sh = &self.shared;
        let Ok((mut send, mut recv, version)) =
            conversation::accept_versioned(&connection, sh.device).await
        else {
            connection.close(1u32.into(), b"refused");
            return;
        };
        let (writer, mut outbound) = mpsc::channel::<Message>(64);
        let generation;
        {
            let _t = sh.transition.lock().await;
            generation = sh.generation.fetch_add(1, Ordering::SeqCst) + 1;
            let previous = sh.session.lock().ok().and_then(|mut s| {
                s.replace(Session {
                    generation,
                    version,
                    writer,
                    connection: connection.clone(),
                })
            });
            match previous {
                // Supersession keeps `face_present`; the old cleanup is fenced off.
                Some(old) => old.connection.close(2u32.into(), b"superseded"),
                None => match sh.backend.set_face_present(true, "face connected").await {
                    Ok(snap) => {
                        let _ = sh.changed.send(snap);
                    }
                    Err(_) => {
                        if let Ok(mut s) = sh.session.lock() {
                            *s = None;
                        }
                        connection.close(3u32.into(), b"presence unavailable");
                        return;
                    }
                },
            }
        }
        let writer_connection = connection.clone();
        let writer_task = tokio::spawn(async move {
            while let Some(message) = outbound.recv().await {
                if conversation::write(&mut send, &message).await.is_err() {
                    break;
                }
            }
            let _ = send.finish();
            writer_connection.closed().await;
        });
        loop {
            let message = tokio::select! {
                m = conversation::read(&mut recv) => match m { Ok(m) => m, Err(_) => break },
                _ = connection.closed() => break,
            };
            match message {
                Message::ConversationTurn {
                    text,
                    turn_id,
                    source,
                } => {
                    if sh
                        .inbound
                        .send(FaceInbound::Turn {
                            turn_id,
                            text,
                            source,
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Message::ConversationCancel { turn_id } => {
                    if let Ok(turns) = sh.turns.lock() {
                        if let Some(turn) = turns.get(&turn_id) {
                            turn.cancel.send_replace(true);
                        }
                    }
                    let _ = sh.inbound.send(FaceInbound::Cancel { turn_id }).await;
                }
                _ => break,
            }
        }
        writer_task.abort();
        let _t = sh.transition.lock().await;
        let current = sh
            .session
            .lock()
            .map(|s| s.as_ref().is_some_and(|s| s.generation == generation))
            .unwrap_or(false);
        if current {
            if let Ok(mut s) = sh.session.lock() {
                *s = None;
            }
            if let Ok(mut turns) = sh.turns.lock() {
                for turn in turns.values() {
                    turn.cancel.send_replace(true);
                }
                turns.clear();
            }
            if let Ok(snap) = sh.backend.set_face_present(false, "face disconnected").await {
                let _ = sh.changed.send(snap);
            }
        }
        connection.close(0u32.into(), b"conversation ended");
    }
}

impl FaceHandle {
    pub fn is_face_present(&self) -> bool {
        self.shared.backend.is_face_present()
    }
    pub fn presence_snapshot(&self) -> FacePresenceSnapshot {
        self.shared.backend.get_snapshot()
    }
    pub fn pairing(&self) -> FacePairing {
        self.shared.pairing.clone()
    }
    pub fn inbound_closed(&self) -> bool {
        self.shared.inbound.is_closed()
    }

    fn session(&self) -> Option<(u32, mpsc::Sender<Message>)> {
        let s = self.shared.session.lock().ok()?;
        s.as_ref().map(|s| (s.version, s.writer.clone()))
    }
    fn open_turn(&self, id: &str) -> Option<watch::Receiver<bool>> {
        let mut turns = self.shared.turns.lock().ok()?;
        let turn = turns.entry(id.to_owned()).or_insert_with(|| Turn {
            cancel: watch::channel(false).0,
            next_chunk: 0,
            chunks_emitted: 0,
            mood_emitted: false,
        });
        (!*turn.cancel.borrow()).then(|| turn.cancel.subscribe())
    }
    fn with_turn<T>(&self, id: &str, f: impl FnOnce(&mut Turn) -> T) -> Option<T> {
        self.shared.turns.lock().ok()?.get_mut(id).map(f)
    }

    /// Say `text` as the next chunk of `turn_id`. `Ok(false)` when no face is present
    /// or the turn was cancelled.
    pub async fn speak(&self, turn_id: &str, text: &str, final_chunk: bool) -> Result<bool> {
        if !self.is_face_present() {
            return Ok(false);
        }
        let Some((version, writer)) = self.session() else {
            return Ok(false);
        };
        let Some(mut cancel) = self.open_turn(turn_id) else {
            return Ok(false);
        };
        let chunk = self
            .with_turn(turn_id, |t| {
                let c = t.next_chunk;
                t.next_chunk += 1;
                c
            })
            .unwrap_or(0);
        let mut stats = AudioStats::default();
        let spoke = match (&self.shared.tts, version >= VERSION_V2) {
            (Some(tts), true) => {
                match stream_audio(tts, &writer, turn_id, chunk, text, final_chunk, &mut cancel, &mut stats).await {
                    Ok(done) => done,
                    // Only a failure before the first audio frame may fall back.
                    Err(e) if stats.frames == 0 => {
                        let _ = e;
                        send_text(&writer, turn_id, text, chunk, final_chunk).await?;
                        true
                    }
                    Err(e) => return Err(e),
                }
            }
            _ => {
                send_text(&writer, turn_id, text, chunk, final_chunk).await?;
                true
            }
        };
        if spoke {
            self.with_turn(turn_id, |t| t.chunks_emitted += 1);
        }
        Ok(spoke)
    }

    pub async fn mood(&self, turn_id: &str, mood: Mood) -> Result<bool> {
        let Some((_, writer)) = self.session().filter(|_| self.is_face_present()) else {
            return Ok(false);
        };
        if self.open_turn(turn_id).is_none() {
            return Ok(false);
        }
        send(
            &writer,
            Message::FaceMood {
                turn_id: turn_id.to_owned(),
                name: mood.name,
                intensity: mood.intensity,
                duration_ms: mood.duration_ms,
            },
        )
        .await?;
        self.with_turn(turn_id, |t| t.mood_emitted = true);
        Ok(true)
    }

    /// Emit `TurnDone` when the turn produced anything, and forget it.
    pub async fn finish_turn(&self, turn_id: &str) -> Result<bool> {
        let Some((_, writer)) = self.session().filter(|_| self.is_face_present()) else {
            return Ok(false);
        };
        let spoke = self
            .shared
            .turns
            .lock()
            .ok()
            .and_then(|mut t| t.remove(turn_id))
            .is_some_and(|t| t.chunks_emitted > 0 || t.mood_emitted);
        if spoke {
            send(&writer, Message::TurnDone { turn_id: turn_id.to_owned() }).await?;
        }
        Ok(spoke)
    }

    pub async fn fail_turn(&self, turn_id: &str) -> Result<bool> {
        let Some((_, writer)) = self.session().filter(|_| self.is_face_present()) else {
            return Ok(false);
        };
        if let Ok(mut t) = self.shared.turns.lock() {
            if let Some(turn) = t.remove(turn_id) {
                turn.cancel.send_replace(true);
            }
        }
        send(&writer, Message::ConversationError { turn_id: turn_id.to_owned() }).await?;
        Ok(true)
    }

    /// Speak `text` to the live face through the platform TTS path (or a text
    /// fallback) as its own proactive turn.
    pub async fn probe_tts(&self, text: &str) -> Result<FaceProbeReceipt> {
        if !self.is_face_present() {
            return Err(FacePresenceError::NotPresent);
        }
        let (version, writer) = self.session().ok_or(FacePresenceError::NotPresent)?;
        let turn_id = uuid_v4();
        let mut cancel = self.open_turn(&turn_id).ok_or(FacePresenceError::Busy)?;
        let mut stats = AudioStats::default();
        let mut fallback_text = true;
        let result: Result<()> = async {
            if let (Some(tts), true) = (&self.shared.tts, version >= VERSION_V2) {
                match stream_audio(tts, &writer, &turn_id, 0, text, true, &mut cancel, &mut stats).await {
                    Ok(_) => {
                        fallback_text = false;
                        return Ok(());
                    }
                    Err(e) if stats.frames > 0 => return Err(e),
                    Err(_) => {}
                }
            }
            send_text(&writer, &turn_id, text, 0, true).await
        }
        .await;
        let outcome = async {
            result?;
            send(&writer, Message::TurnDone { turn_id: turn_id.clone() }).await?;
            // A busy device rejects the proactive turn with an immediate cancel.
            match tokio::time::timeout(PROBE_REJECTION_WINDOW, cancel.wait_for(|c| *c)).await {
                Ok(_) => Err(FacePresenceError::Busy),
                Err(_) => Ok(()),
            }
        }
        .await;
        if let Ok(mut t) = self.shared.turns.lock() {
            t.remove(&turn_id);
        }
        outcome?;
        Ok(FaceProbeReceipt {
            turn_id,
            presence_revision: self.presence_snapshot().revision,
            negotiated_version: version,
            audio_frames: stats.frames,
            pcm_bytes: stats.bytes,
            fallback_text,
        })
    }
}

#[derive(Default)]
struct AudioStats {
    frames: u32,
    bytes: usize,
}
async fn send(writer: &mpsc::Sender<Message>, message: Message) -> Result<()> {
    writer.send(message).await.map_err(|_| FacePresenceError::Closed)
}
async fn send_text(
    writer: &mpsc::Sender<Message>,
    turn_id: &str,
    text: &str,
    chunk: u32,
    final_chunk: bool,
) -> Result<()> {
    send(
        writer,
        Message::SpeechReply {
            turn_id: turn_id.to_owned(),
            text: text.to_owned(),
            chunk,
            final_chunk,
        },
    )
    .await
}

/// Stream one text chunk as `SpeechAudio`. `seq 0` leaves as soon as the first
/// complete samples arrive; later frames coalesce small TLS reads to 2400..=4800
/// bytes, flushing after a 20 ms pause. Returns `Ok(false)` when cancelled.
#[allow(clippy::too_many_arguments)]
async fn stream_audio(
    tts: &FaceTts,
    writer: &mpsc::Sender<Message>,
    turn_id: &str,
    chunk: u32,
    text: &str,
    final_chunk: bool,
    cancel: &mut watch::Receiver<bool>,
    stats: &mut AudioStats,
) -> Result<bool> {
    let synth = tts.synthesizer.clone();
    let secrets = tts.secrets.clone();
    let owned = text.to_owned();
    // Credential lookup may block on broker IPC.
    let request = tokio::task::spawn_blocking(move || {
        synth.request(&mut |name: &str| secrets(name), &owned)
    })
    .await
    .map_err(|_| FacePresenceError::Closed)?
    .map_err(FacePresenceError::Speech)?;
    let mut stream = tokio::select! {
        r = request => r.map_err(FacePresenceError::Speech)?,
        _ = cancel.wait_for(|c| *c) => return Ok(false),
    };
    let frame = |seq: u32, pcm: &[u8], last: bool| Message::SpeechAudio {
        turn_id: turn_id.to_owned(),
        chunk,
        seq,
        pcm: encode_base64(pcm),
        final_audio: last,
        final_chunk: last && final_chunk,
    };
    let mut seq = 0u32;
    let mut buf: Vec<u8> = Vec::new();
    let mut eof = false;
    while !eof {
        let want = if seq == 0 { COALESCE_MAX } else { COALESCE_MAX - buf.len() };
        let read = stream.next_chunk(want.max(2));
        let next = if buf.is_empty() {
            tokio::select! {
                r = read => Some(r),
                _ = cancel.wait_for(|c| *c) => return Ok(false),
            }
        } else {
            tokio::select! {
                r = tokio::time::timeout(COALESCE_PAUSE, read) => r.ok(),
                _ = cancel.wait_for(|c| *c) => return Ok(false),
            }
        };
        match next {
            Some(Ok(Some(bytes))) => buf.extend(bytes),
            Some(Ok(None)) => eof = true,
            Some(Err(e)) => return Err(FacePresenceError::Speech(e)),
            None => {} // inter-chunk pause: flush what we have
        }
        let flush = seq == 0 || eof || buf.len() >= COALESCE_MIN || next_is_pause(&buf, eof);
        if !buf.is_empty() && flush && !eof {
            stats.frames += 1;
            stats.bytes += buf.len();
            send(writer, frame(seq, &buf, false)).await?;
            seq += 1;
            buf.clear();
        }
    }
    // EOF: the final frame carries any remainder (possibly empty after seq 0).
    stats.frames += 1;
    stats.bytes += buf.len();
    send(writer, frame(seq, &buf, true)).await?;
    Ok(true)
}
fn next_is_pause(buf: &[u8], eof: bool) -> bool {
    !buf.is_empty() && !eof
}

pub struct FacePresenceConfig {
    pub secret_key: SecretKey,
    /// Loopback only (`127.0.0.1:port`).
    pub bind_addr: std::net::SocketAddr,
    pub paired_device: EndpointId,
    /// SQLite database for the standalone presence `Store`.
    pub store_path: PathBuf,
    pub face_coglet: String,
    pub tts: Option<FaceTts>,
}

/// Standalone host: loopback-only iroh endpoint plus a private presence `Store`.
pub struct FacePresenceHost {
    service: FacePresenceService,
    endpoint: Endpoint,
    pairing: FacePairing,
    inbound: Option<mpsc::Receiver<FaceInbound>>,
    accept: tokio::task::JoinHandle<()>,
}
impl FacePresenceHost {
    pub async fn bind(config: FacePresenceConfig) -> Result<Self> {
        let setup = |e: &dyn std::fmt::Display| FacePresenceError::Setup(e.to_string());
        if !config.bind_addr.ip().is_loopback() {
            return Err(FacePresenceError::Setup("bind address must be loopback".into()));
        }
        let endpoint = Endpoint::builder(presets::Minimal)
            .secret_key(config.secret_key)
            .transport_config(conversation_transport_config().map_err(|e| setup(&e))?)
            .alpns(vec![conversation::ALPN.to_vec()])
            // bind_addr replaces only its own family's default; drop both wildcards first.
            .clear_ip_transports()
            .bind_addr(config.bind_addr)
            .map_err(|e| setup(&e))?
            .bind()
            .await
            .map_err(|e| setup(&e))?;
        let store = Store::open(&config.store_path)?;
        let backend: Arc<dyn PresenceBackend> = Arc::new(StorePresenceBackend::new(
            store,
            endpoint.id(),
            &config.face_coglet,
        ));
        let pairing = FacePairing {
            hub: endpoint.id().to_string(),
            device: config.paired_device.to_string(),
            addresses: endpoint.addr().ip_addrs().map(|a| a.to_string()).collect(),
        };
        let (service, inbound) =
            FacePresenceService::start(backend, config.paired_device, pairing.clone(), config.tts)
                .await?;
        let accept = {
            let (endpoint, service) = (endpoint.clone(), service.clone());
            let limit = Arc::new(tokio::sync::Semaphore::new(8));
            tokio::spawn(async move {
                while let Some(incoming) = endpoint.accept().await {
                    let Ok(permit) = limit.clone().try_acquire_owned() else {
                        drop(incoming);
                        continue;
                    };
                    let service = service.clone();
                    tokio::spawn(async move {
                        let _permit = permit;
                        if let Ok(Ok(connection)) =
                            tokio::time::timeout(Duration::from_secs(10), incoming).await
                        {
                            service.serve_connection(connection).await;
                        }
                    });
                }
            })
        };
        Ok(Self {
            service,
            endpoint,
            pairing,
            inbound: Some(inbound),
            accept,
        })
    }
    pub fn handle(&self) -> FaceHandle {
        self.service.handle()
    }
    pub fn service(&self) -> &FacePresenceService {
        &self.service
    }
    pub fn pairing(&self) -> FacePairing {
        self.pairing.clone()
    }
    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }
    pub fn take_inbound(&mut self) -> Option<mpsc::Receiver<FaceInbound>> {
        self.inbound.take()
    }
    pub async fn close(self) {
        self.accept.abort();
        self.endpoint.close().await;
    }
}
impl Drop for FacePresenceHost {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

/// Load (or atomically create, mode 0600) the host's iroh identity.
pub fn load_or_create_identity(path: &Path) -> Result<SecretKey> {
    use std::{
        fs::{self, OpenOptions},
        io::Write,
        os::unix::fs::{OpenOptionsExt, PermissionsExt},
    };
    let setup = |e: &dyn std::fmt::Display| FacePresenceError::Setup(e.to_string());
    let private = |p: &Path| -> std::io::Result<bool> {
        let m = fs::symlink_metadata(p)?;
        Ok(m.is_file() && m.permissions().mode() & 0o077 == 0)
    };
    match fs::symlink_metadata(path) {
        Ok(_) => {
            if !private(path).map_err(|e| setup(&e))? {
                return Err(FacePresenceError::Setup("identity must be a private regular file".into()));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let key = SecretKey::generate();
            let staging = path.with_extension(format!("{}.pending", key.public()));
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&staging)
                .map_err(|e| setup(&e))?;
            file.write_all(hex::encode(key.to_bytes()).as_bytes())
                .and_then(|_| file.sync_all())
                .map_err(|e| setup(&e))?;
            fs::rename(&staging, path).map_err(|e| setup(&e))?;
            if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
                let _ = fs::File::open(dir).and_then(|d| d.sync_all());
            }
        }
        Err(e) => return Err(setup(&e)),
    }
    if !private(path).map_err(|e| setup(&e))? {
        return Err(FacePresenceError::Setup("identity must be a private regular file".into()));
    }
    let bytes: [u8; 32] = hex::decode(fs::read_to_string(path).map_err(|e| setup(&e))?.trim())
        .map_err(|e| setup(&e))?
        .try_into()
        .map_err(|_| FacePresenceError::Setup("invalid identity key".into()))?;
    Ok(SecretKey::from_bytes(&bytes))
}
