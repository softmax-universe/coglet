//! Platform `Face` Presence: the paired device's live conversation stream is a
//! durable `presence` member, and the hub can speak to it proactively (streamed
//! 24 kHz PCM neural TTS on conversation v2, text replies on v1).
//!
//! Layers: [`PresenceBackend`] (durable `Store`/`Kernel` transitions, all blocking
//! SQLite work off the async workers) -> [`FacePresenceService`] (one pinned device,
//! generation-fenced sessions) -> [`FacePresenceHost`] (standalone loopback QUIC
//! endpoint). A `Kernel` host mounts `conversation::ALPN` on its own endpoint and
//! calls [`FacePresenceService::serve_connection`].
use crate::{Error, Store};
use coglet_llm::pcm_synthesizer::{PcmSynthesizer, PcmSynthesizerConfig};
use coglet_proto::conversation::{
    self, Message, Mood, Source, VERSION_V2, VERSION_V3, VERSION_V4, VERSION_V5, VERSION_V6,
    VERSION_V8, conversation_transport_config, encode_base64,
};
use iroh::{
    Endpoint, EndpointId, SecretKey,
    endpoint::{Connection, presets},
};
use pending::presence_for_version;
use std::{
    collections::HashMap,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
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
        image: Option<conversation::ConversationImage>,
        /// v3: latest foreground `seq` the device had observed for this turn.
        focus_seq: Option<u64>,
        /// Local connection generation, not a wire field.
        generation: u64,
    },
    /// v3: the device's frontmost application changed.
    ForegroundChanged {
        /// Local connection generation, not a wire field.
        generation: u64,
        seq: u64,
        app_bundle_id: String,
        app_name: String,
        executable_name: String,
        process_tag: Option<String>,
    },
    ConsumeUpdates {
        domain: String,
        turn_id: String,
        generation: u64,
    },
    /// v6: unread updates the user closed.
    DismissUpdates {
        domain: String,
        ids: Vec<String>,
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

pub(super) fn random16() -> [u8; 16] {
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

mod backend;
mod pending;
mod reply_mode;
pub use backend::{KernelPresenceBackend, StorePresenceBackend};

/// Blocking secret lookup used by platform TTS.
pub type SecretResolver = Arc<dyn Fn(&str) -> coglet_llm::Result<String> + Send + Sync>;

/// Platform TTS wiring. `secrets` is resolved on a blocking thread.
#[derive(Clone)]
pub struct FaceTts {
    pub synthesizer: Arc<PcmSynthesizer>,
    pub secrets: SecretResolver,
}
impl FaceTts {
    pub fn new(config: PcmSynthesizerConfig, secrets: SecretResolver) -> Result<Self> {
        Ok(Self {
            synthesizer: Arc::new(PcmSynthesizer::new(config).map_err(FacePresenceError::Setup)?),
            secrets,
        })
    }
}

struct Session {
    generation: u64,
    version: u32,
    writer: mpsc::Sender<Message>,
    /// v5: cleared while the device shows replies as text only.
    audio: Arc<AtomicBool>,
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
    /// Versions offered during the handshake.
    versions: &'static [u32],
    /// Latest `PresenceUpdate`, replayed to every v3 session that attaches.
    presence: Mutex<Option<Message>>,
    /// Latest `SitePresence`, replayed to every v8 session that attaches.
    site: Mutex<Option<Message>>,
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
        Self::start_with_versions(backend, paired_device, pairing, tts, &conversation::OFFER).await
    }
    /// Like [`start`](Self::start) but accepts the given conversation versions
    /// (e.g. `&conversation::OFFER_V3` to enable app-presence frames).
    pub async fn start_with_versions(
        backend: Arc<dyn PresenceBackend>,
        paired_device: EndpointId,
        pairing: FacePairing,
        tts: Option<FaceTts>,
        versions: &'static [u32],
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
                versions,
                presence: Mutex::new(None),
                site: Mutex::new(None),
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
            conversation::accept_versioned_with(&connection, sh.device, sh.versions).await
        else {
            connection.close(1u32.into(), b"refused");
            return;
        };
        let (writer, mut outbound) = mpsc::channel::<Message>(64);
        let replay = writer.clone();
        let audio = Arc::new(AtomicBool::new(true));
        let generation;
        {
            let _t = sh.transition.lock().await;
            generation = sh.generation.fetch_add(1, Ordering::SeqCst) + 1;
            let previous = sh.session.lock().ok().and_then(|mut s| {
                s.replace(Session {
                    generation,
                    version,
                    writer,
                    audio: audio.clone(),
                    connection: connection.clone(),
                })
            });
            // Re-attach is a new focus-sequence session even when presence
            // remains true. The old cleanup is generation fenced below.
            if let Some(old) = previous {
                old.connection.close(2u32.into(), b"superseded");
            }
            match sh.backend.set_face_present(true, "face connected").await {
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
            }
        }
        // Replay while still holding no lock: the channel is fresh, so this cannot block.
        if version >= VERSION_V3
            && let Some(update) = sh.presence.lock().ok().and_then(|p| p.clone())
        {
            let _ = replay.try_send(presence_for_version(update, version));
        }
        if version >= VERSION_V8
            && let Some(update) = sh.site.lock().ok().and_then(|p| p.clone())
        {
            let _ = replay.try_send(update);
        }
        drop(replay);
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
                    focus_seq,
                } => {
                    if sh
                        .inbound
                        .send(FaceInbound::Turn {
                            turn_id,
                            text,
                            source,
                            image: None,
                            focus_seq,
                            generation,
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Message::ConversationImageTurn {
                    text,
                    turn_id,
                    image,
                } if version >= 7 => {
                    if sh
                        .inbound
                        .send(FaceInbound::Turn {
                            turn_id,
                            text,
                            source: Source::Text,
                            image: Some(image),
                            focus_seq: None,
                            generation,
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Message::ConversationCancel { turn_id } => {
                    if let Ok(turns) = sh.turns.lock()
                        && let Some(turn) = turns.get(&turn_id)
                    {
                        turn.cancel.send_replace(true);
                    }
                    let _ = sh.inbound.send(FaceInbound::Cancel { turn_id }).await;
                }
                Message::ForegroundChanged {
                    seq,
                    app_bundle_id,
                    app_name,
                    executable_name,
                    process_tag,
                } if version >= VERSION_V3 => {
                    if sh
                        .inbound
                        .send(FaceInbound::ForegroundChanged {
                            generation,
                            seq,
                            app_bundle_id,
                            app_name,
                            executable_name,
                            process_tag,
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Message::ConsumeDomainUpdates { domain, turn_id } if version >= VERSION_V4 => {
                    let msg = FaceInbound::ConsumeUpdates {
                        domain,
                        turn_id,
                        generation,
                    };
                    if sh.inbound.send(msg).await.is_err() {
                        break;
                    }
                }
                Message::ReplyMode { audio: wanted } if version >= VERSION_V5 => {
                    audio.store(wanted, Ordering::SeqCst);
                }
                Message::DismissDomainUpdates { domain, ids } if version >= VERSION_V6 => {
                    let msg = FaceInbound::DismissUpdates { domain, ids };
                    if sh.inbound.send(msg).await.is_err() {
                        break;
                    }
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
            if let Ok(snap) = sh
                .backend
                .set_face_present(false, "face disconnected")
                .await
            {
                let _ = sh.changed.send(snap);
            }
        }
        connection.close(0u32.into(), b"conversation ended");
    }
}

impl FaceHandle {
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

    /// Identifies the connection that originated an inbound turn.
    pub fn generation(&self) -> u64 {
        self.shared.generation.load(Ordering::SeqCst)
    }

    pub fn is_face_present(&self) -> bool {
        self.shared.backend.is_face_present()
    }
    pub fn presence_snapshot(&self) -> FacePresenceSnapshot {
        self.shared.backend.get_snapshot()
    }
    pub fn pairing(&self) -> FacePairing {
        self.shared.pairing.clone()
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
        let spoke = match (
            &self.shared.tts,
            version >= VERSION_V2 && self.wants_audio(),
        ) {
            (Some(tts), true) => {
                self.caption(version, &writer, turn_id, chunk, text).await?;
                match stream_audio(
                    tts,
                    &writer,
                    turn_id,
                    chunk,
                    text,
                    final_chunk,
                    &mut cancel,
                    &mut stats,
                )
                .await
                {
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
            .is_some_and(|t| !*t.cancel.borrow() && (t.chunks_emitted > 0 || t.mood_emitted));
        if spoke {
            send(
                &writer,
                Message::TurnDone {
                    turn_id: turn_id.to_owned(),
                },
            )
            .await?;
        }
        Ok(spoke)
    }

    pub async fn fail_turn(&self, turn_id: &str) -> Result<bool> {
        let Some((_, writer)) = self.session().filter(|_| self.is_face_present()) else {
            return Ok(false);
        };
        if let Ok(mut t) = self.shared.turns.lock()
            && let Some(turn) = t.remove(turn_id)
        {
            turn.cancel.send_replace(true);
        }
        send(
            &writer,
            Message::ConversationError {
                turn_id: turn_id.to_owned(),
            },
        )
        .await?;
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
            if let (Some(tts), true) = (
                &self.shared.tts,
                version >= VERSION_V2 && self.wants_audio(),
            ) {
                self.caption(version, &writer, &turn_id, 0, text).await?;
                match stream_audio(
                    tts,
                    &writer,
                    &turn_id,
                    0,
                    text,
                    true,
                    &mut cancel,
                    &mut stats,
                )
                .await
                {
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
            send(
                &writer,
                Message::TurnDone {
                    turn_id: turn_id.clone(),
                },
            )
            .await?;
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
    writer
        .send(message)
        .await
        .map_err(|_| FacePresenceError::Closed)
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
    let request =
        tokio::task::spawn_blocking(move || synth.request(&mut |name: &str| secrets(name), &owned))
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
        let want = if seq == 0 {
            COALESCE_MAX
        } else {
            COALESCE_MAX - buf.len()
        };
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
        Self::bind_with_versions(config, &conversation::OFFER).await
    }
    /// Like [`bind`](Self::bind), accepting the given conversation versions.
    pub async fn bind_with_versions(
        config: FacePresenceConfig,
        versions: &'static [u32],
    ) -> Result<Self> {
        let setup = |e: &dyn std::fmt::Display| FacePresenceError::Setup(e.to_string());
        if !config.bind_addr.ip().is_loopback() {
            return Err(FacePresenceError::Setup(
                "bind address must be loopback".into(),
            ));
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
        let (service, inbound) = FacePresenceService::start_with_versions(
            backend,
            config.paired_device,
            pairing.clone(),
            config.tts,
            versions,
        )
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
                return Err(FacePresenceError::Setup(
                    "identity must be a private regular file".into(),
                ));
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
        return Err(FacePresenceError::Setup(
            "identity must be a private regular file".into(),
        ));
    }
    let bytes: [u8; 32] = hex::decode(fs::read_to_string(path).map_err(|e| setup(&e))?.trim())
        .map_err(|e| setup(&e))?
        .try_into()
        .map_err(|_| FacePresenceError::Setup("invalid identity key".into()))?;
    Ok(SecretKey::from_bytes(&bytes))
}
