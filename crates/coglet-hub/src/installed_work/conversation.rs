//! ADR-0058 option 1: `local-3` conversation ingress on the installed Work host.
//! Exactly `conversation.send` and `conversation.reply.get`, on a service-UID
//! socket, for the one mapping in the protected host configuration.
use super::{RuntimeRef, TargetSettings, send};
use crate::{
    Error, Store,
    operator::{
        PeerIdentity, Request,
        service::common_error,
        socket::{OperatorSocket, StateLock, read_frame, write_response},
    },
};
use coglet_runtime::{
    DeviceHandler, PrivateIngressState, SurfaceBinding, SurfaceSession, TargetPin,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use tokio::{sync::oneshot, task::JoinHandle};

const CATALOG: &str = include_str!("../../../../spec/products/babybear/messaging.catalog.v1.json");
const CATALOG_SHA256: &str =
    include_str!("../../../../spec/products/babybear/messaging.catalog.v1.sha256");
const MESSAGE: &str = "messaging.chat_message";
const SEND: &str = "messaging.chat_send";
const RECEIPT: &str = "messaging.chat_receipt";
/// What this source may emit. It never emits `chat_receipt`.
const EVENTS: [&str; 2] = [MESSAGE, SEND];
/// The owner coglet answers request `<id>` by writing `<id>.json` here.
const REPLIES: &str = "/data/conversation/replies";
const MAX_REPLY_FILE: usize = 131_072;
const GRANT_US: u64 = 365 * 24 * 3600 * 1_000_000;
const BEAT: Duration = Duration::from_millis(500);

/// The one UID mapping. It is read only from the protected host configuration;
/// no socket operation creates or changes it.
#[derive(Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    socket_dir: PathBuf,
    uid: u32,
    owner: String,
    source: String,
    actor: String,
}

fn service_uid() -> u32 {
    // SAFETY: geteuid has no arguments and cannot invalidate Rust memory.
    unsafe { libc::geteuid() }
}

impl Config {
    /// The source and owner must be dedicated: a Work target's queue admits
    /// only Work events.
    pub(super) fn check(&self, work: &[TargetSettings]) -> Result<(), String> {
        SurfaceBinding::new(self.source.clone(), vec![self.owner.clone()])
            .map_err(|_| "conversation source or owner invalid")?;
        if !self.socket_dir.is_absolute()
            || self.uid != service_uid()
            || self.actor.is_empty()
            || self.actor.len() > 256
            || !self.actor.bytes().all(|b| b.is_ascii_graphic())
            || work
                .iter()
                .any(|w| w.source == self.source || w.target == self.owner)
        {
            return Err("conversation mapping refused".into());
        }
        Ok(())
    }
}

/// Before serving: a queued send of a removed or changed mapping is discarded.
pub(super) async fn revoke_unmapped(
    config: Option<&Config>,
    handler: &DeviceHandler,
) -> Result<(), String> {
    handler
        .revoke_retained_ingress(config.map(|c| (c.owner.clone(), c.source.clone())))
        .await
        .map_err(|_| "conversation revocation refused".into())
}

fn pins_messaging(pin: &TargetPin) -> bool {
    let wanted = CATALOG_SHA256.trim();
    pin.trusted_extension_catalog
        .iter()
        .flat_map(|p| std::iter::once(p).chain(p.additional.iter()))
        .chain(pin.trusted_extension_catalogs.iter().flatten())
        .any(|p| p.sha256 == wanted)
}

/// The only reply shape disclosed: a catalog `chat_message` for the
/// conversation that the request came from.
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    network: String,
    conversation_id: String,
    message_id: String,
    sender_id: String,
    text: String,
    received_ms: u64,
}

fn reply_message(file: &[u8], send: &Value) -> Option<Reply> {
    if file.len() > MAX_REPLY_FILE {
        return None;
    }
    let reply: Reply = serde_json::from_slice(file).ok()?;
    let id = |v: &str| !v.is_empty() && v.chars().count() <= 256;
    (send["network"] == reply.network.as_str()
        && send["conversation_id"] == reply.conversation_id.as_str()
        && id(&reply.message_id)
        && id(&reply.sender_id)
        && reply.text.len() <= 16_384)
        .then_some(reply)
}

/// Single owner of the source session, on one blocking thread.
struct Owner {
    handler: DeviceHandler,
    runtime: RuntimeRef,
    store: Arc<Mutex<Store>>,
    config: Config,
    session: Option<SurfaceSession>,
    beaten: Instant,
    /// [`GRANT_US`], except where a test needs a grant to expire.
    grant_us: u64,
}

impl Owner {
    fn now(&self) -> crate::Result<u64> {
        self.runtime
            .lock()
            .map_err(|_| Error::Unavailable)?
            .supervised_now()
            .map_err(|_| Error::Unavailable)
    }

    fn open(&self) -> crate::Result<SurfaceSession> {
        let now = self.now()?;
        let source = &self.config.source;
        let mut s = SurfaceSession::with_service(
            SurfaceBinding::new(source.clone(), vec![self.config.owner.clone()])
                .map_err(|_| Error::Denied)?,
            self.runtime.clone(),
        )
        .map_err(|_| Error::Unavailable)?;
        let epoch = s.grant_epoch().checked_add(1).ok_or(Error::Full)?;
        send(
            &mut s,
            now,
            json!({"type":"hello","body":{"surface":source,"offer":{"versions":["0.2","0.1"]},"clock":now,"correlation_id":"a".repeat(32)}}),
        )?;
        let catalog: Value = serde_json::from_str(CATALOG)?;
        let schemas: serde_json::Map<String, Value> = EVENTS
            .iter()
            .map(|op| ((*op).into(), catalog["operations"][op]["input"].clone()))
            .collect();
        send(
            &mut s,
            now,
            json!({"type":"capabilities","body":{"revision":1,"clock":now,"entries":[{"name":"messaging.store","events":EVENTS,"reads":[],"actions":[],"exclusive":[],"schemas":schemas}],"correlation_id":"b".repeat(32)}}),
        )?;
        // One long retained grant: replacing it raises the epoch, which
        // discards every queued unattempted event of this source.
        if !s.resume_retained_grant(now).map_err(|_| Error::Denied)? {
            let expires = now.checked_add(self.grant_us).ok_or(Error::Invalid)?;
            send(
                &mut s,
                now,
                json!({"type":"grants","body":{"epoch":epoch,"entries":[{"coglet":self.config.owner,"operations":EVENTS,"resources":[],"expires":expires}],"correlation_id":"c".repeat(32)}}),
            )?;
            s.retain_grant(&self.config.owner, now)
                .map_err(|_| Error::Unavailable)?;
        }
        Ok(s)
    }

    /// Keep the session inside its inactivity bound and offer queued events to
    /// the owner. A closed session is replaced and
    /// resumes the retained grant.
    fn beat(&mut self) -> crate::Result<()> {
        self.beaten = Instant::now();
        if self.session.as_ref().is_none_or(SurfaceSession::is_closed) {
            self.session = None;
            self.session = Some(self.open()?);
        }
        let now = self.now()?;
        let session = self.session.as_mut().ok_or(Error::Unavailable)?;
        send(
            session,
            now,
            json!({"type":"health","body":{"state":"ready","clock":now,"pending":0,"correlation_id":"d".repeat(32)}}),
        )?;
        if session.pump_dispatch(now).is_err() {
            eprintln!("installed Work conversation dispatch refused");
        }
        while session.pop().is_some() {}
        Ok(())
    }

    fn handle(&mut self, peer: PeerIdentity, request: &Request) -> Value {
        let value = request.value();
        self.execute(peer, request).unwrap_or_else(|error| {
            json!({"version":"local-3","operation_id":value["operation_id"],"op":value["op"],
                "receipt":null,"result":null,"error":common_error(&error)})
        })
    }

    fn execute(&mut self, peer: PeerIdentity, request: &Request) -> crate::Result<Value> {
        if peer.uid != service_uid() || peer.uid != self.config.uid {
            return Err(Error::Denied);
        }
        match request.value()["op"].as_str() {
            Some("conversation.send") => self.send_message(peer, request),
            Some("conversation.reply.get") => self.reply(request),
            _ => Err(Error::Invalid),
        }
    }

    /// `applied` means recorded in the owner's WAL. It never means processed or
    /// delivered.
    fn send_message(&mut self, peer: PeerIdentity, request: &Request) -> crate::Result<Value> {
        let response = self
            .store
            .lock()
            .map_err(|_| Error::Unavailable)?
            .operator_admit(peer, request)?;
        if response["receipt"]["state"] != "queued" {
            return Ok(response);
        }
        let error = match self.admit(peer.uid, request.value()) {
            Ok(()) => None,
            Err(Error::Denied) => Some(common_error(&Error::Denied)),
            // Still queued: retrying the same operation ID reconciles it.
            Err(error) => return Err(error),
        };
        self.store
            .lock()
            .map_err(|_| Error::Unavailable)?
            .operator_finish(peer.uid, request, error, |_| Ok(Value::Null))
    }

    fn admitted(&self, event_id: &str) -> crate::Result<bool> {
        Ok(self
            .runtime
            .lock()
            .map_err(|_| Error::Unavailable)?
            .private_ingress_receipt(event_id)
            .is_some())
    }

    fn admit(&mut self, uid: u32, value: &Value) -> crate::Result<()> {
        let id = value["operation_id"].as_str().ok_or(Error::Invalid)?;
        let event_id = format!("local-3:{uid}:{id}");
        // A crash after the WAL commit and before the operator receipt.
        if self.admitted(&event_id)? {
            return Ok(());
        }
        // The reply file and the receipt are keyed by request_id alone.
        if let Some(request) = value["params"]["payload"]["request_id"].as_str()
            && self
                .runtime
                .lock()
                .map_err(|_| Error::Unavailable)?
                .private_ingress_outcome(&self.config.source, SEND, request)
                .is_some()
        {
            return Err(Error::Denied);
        }
        self.beat()?;
        let now = self.now()?;
        let seq = self
            .runtime
            .lock()
            .map_err(|_| Error::Unavailable)?
            .next_work_source_sequence(&self.config.source)
            .map_err(|_| Error::Full)?;
        let event = json!({"source":self.config.source,"kind":value["params"]["kind"],"seq":seq,
            "logical_time":now,"correlation_id":id,"payload":value["params"]["payload"]});
        let session = self.session.as_ref().ok_or(Error::Unavailable)?;
        // A service UID is no person or device: all three name the OS identity
        // and this host.
        let person = format!("service-uid:{uid}");
        let node = format!("device:{}", self.handler.config().device);
        let peer = format!("unix-peer-uid:{uid}");
        // About one second, inside the session's inactivity bound.
        for _ in 0..100 {
            let context = session
                .private_ingress_context(
                    &person,
                    &node,
                    &peer,
                    &self.config.actor,
                    1,
                    &event_id,
                    &event,
                )
                .map_err(|_| Error::Unavailable)?;
            if self
                .handler
                .admit_private_ingress(&self.config.owner, session, context)
                .is_ok()
            {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if self.admitted(&event_id)? {
            Ok(())
        } else {
            Err(Error::Denied)
        }
    }

    fn permit(&self, kind: &str) -> crate::Result<coglet_runtime::PrivateExportPermit> {
        self.handler
            .authorize_private_export(
                &self.config.owner,
                &self.config.source,
                kind,
                &self.config.actor,
            )
            .map_err(|_| Error::Denied)
    }

    /// The receipt and reply for one `chat_send`, produced from the owner's
    /// WAL. Nothing while the request is unknown or still queued.
    fn outcome(&self, request_id: &str) -> crate::Result<(Vec<Value>, Vec<Reply>)> {
        let runtime = self.runtime.lock().map_err(|_| Error::Unavailable)?;
        let Some((event, state)) =
            runtime.private_ingress_outcome(&self.config.source, SEND, request_id)
        else {
            return Ok((Vec::new(), Vec::new()));
        };
        let delivered = match state {
            PrivateIngressState::Queued => return Ok((Vec::new(), Vec::new())),
            PrivateIngressState::Committed => true,
            PrivateIngressState::Dropped => false,
        };
        let mut receipt = json!({"request_id":request_id,"delivered":delivered});
        let mut messages = Vec::new();
        if delivered {
            let path = format!("{REPLIES}/{request_id}.json");
            let file = runtime
                .private_derived_read(&self.config.actor, &path)
                .map_err(|_| Error::Denied)?;
            if let Some(reply) = file.and_then(|f| reply_message(&f, &event["payload"])) {
                receipt["message_id"] = json!(reply.message_id);
                messages.push(reply);
            }
        }
        Ok((vec![receipt], messages))
    }

    /// Read-only and not retained: polling must not consume operator quota, and
    /// private bytes are not copied into the Store.
    fn reply(&self, request: &Request) -> crate::Result<Value> {
        let value = request.value();
        let id = value["params"]["request_id"]
            .as_str()
            .ok_or(Error::Invalid)?;
        let permits = [self.permit(RECEIPT)?, self.permit(MESSAGE)?];
        let (receipts, messages) = self.outcome(id)?;
        for permit in &permits {
            self.handler
                .recheck_private_export(permit)
                .map_err(|_| Error::Denied)?;
        }
        Ok(
            json!({"version":"local-3","operation_id":value["operation_id"],"op":value["op"],
            "receipt":{"operation_id":value["operation_id"],"state":"applied","step":0,"error":null},
            "result":{"receipts":receipts,"messages":messages},"error":null}),
        )
    }
}

type Job = (PeerIdentity, Request, oneshot::Sender<Value>);

async fn serve(
    mut stream: tokio::net::UnixStream,
    peer: PeerIdentity,
    jobs: mpsc::SyncSender<Job>,
) {
    let Ok(bytes) = read_frame(&mut stream).await else {
        return;
    };
    let Ok(request) = Request::parse_conversation(&bytes) else {
        return;
    };
    let (reply, response) = oneshot::channel();
    if jobs.try_send((peer, request, reply)).is_ok()
        && let Ok(response) = response.await
    {
        let _ = write_response(&mut stream, &response).await;
    }
}

async fn accept(socket: OperatorSocket, jobs: mpsc::SyncSender<Job>) {
    let mut tasks = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            incoming = socket.accept() => match incoming {
                Ok((stream, peer)) if tasks.len() < 8 => {
                    tasks.spawn(serve(stream, peer, jobs.clone()));
                }
                Ok(_) => {}
                // Includes every non-service UID, refused before any read.
                Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            },
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
        }
    }
}

pub(super) struct Server {
    stop: Arc<AtomicBool>,
    accept: JoinHandle<()>,
    worker: Option<JoinHandle<()>>,
}

impl Server {
    pub(super) async fn start(
        config: Config,
        handler: DeviceHandler,
        store: Arc<Mutex<Store>>,
        peers: &BTreeSet<iroh::EndpointId>,
    ) -> Result<Self, String> {
        let device = handler.config();
        if !device
            .targets
            .get(&config.owner)
            .is_some_and(pins_messaging)
        {
            return Err("conversation owner lacks the pinned messaging catalog".into());
        }
        if [device.device, device.hub]
            .iter()
            .chain(peers)
            .any(|id| config.source == format!("surface:{id}"))
        {
            return Err("conversation source must not be a device".into());
        }
        handler
            .provision_private_owner(
                &config.owner,
                &config.source,
                vec![MESSAGE.into(), RECEIPT.into(), SEND.into()],
                BTreeSet::from([config.actor.clone()]),
            )
            .await
            .map_err(|_| "conversation private owner refused")?;
        let runtime = handler
            .share_service(&config.owner)
            .ok_or("conversation receiver unavailable")?;
        let lock = StateLock::acquire(&config.socket_dir)
            .map_err(|_| "conversation socket directory refused")?;
        let socket = OperatorSocket::bind_locked_named(&lock, "conversation.sock")
            .await
            .map_err(|_| "conversation socket unavailable")?;
        let mut owner = Owner {
            handler,
            runtime,
            store,
            config,
            session: None,
            beaten: Instant::now(),
            grant_us: GRANT_US,
        };
        let mut owner = tokio::task::spawn_blocking(move || owner.beat().map(|()| owner))
            .await
            .map_err(|_| "conversation session failed")?
            .map_err(|_| "conversation session refused")?;
        let (jobs, queue) = mpsc::sync_channel::<Job>(8);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let worker = tokio::task::spawn_blocking(move || {
            while !stopped.load(Ordering::Acquire) {
                match queue.recv_timeout(Duration::from_millis(50)) {
                    Ok((peer, request, reply)) => {
                        let _ = reply.send(owner.handle(peer, &request));
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
                if owner.beaten.elapsed() >= BEAT && owner.beat().is_err() {
                    eprintln!("installed Work conversation session refused");
                }
            }
            // The retained grant keeps what this session queued.
            if let Some(mut session) = owner.session.take() {
                session.disconnect();
            }
        });
        Ok(Self {
            stop,
            accept: tokio::spawn(accept(socket, jobs)),
            worker: Some(worker),
        })
    }

    /// Conversation depends on no Work peer: if Work ended by itself, keep
    /// serving until the host is stopped, then shut down.
    pub(super) async fn outlive_work(
        self,
        work_ended: Option<&str>,
        stop: &mut oneshot::Receiver<()>,
    ) {
        if let Some(reason) = work_ended {
            eprintln!("installed Work ended: {reason}; conversation retained");
            let _ = stop.await;
        }
        self.shutdown().await;
    }

    /// Ends the source session. Its queued events stay for the next start.
    pub(super) async fn shutdown(mut self) {
        self.stop.store(true, Ordering::Release);
        self.accept.abort();
        let _ = (&mut self.accept).await;
        if let Some(worker) = self.worker.take() {
            let _ = worker.await;
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.accept.abort();
    }
}

#[cfg(test)]
mod tests;
