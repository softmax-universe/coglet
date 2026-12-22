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
use coglet_runtime::{DeviceHandler, SurfaceBinding, SurfaceSession, TargetPin};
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
const RECEIPT: &str = "messaging.chat_receipt";
/// What this source may emit. It never emits `chat_receipt`.
const EVENTS: [&str; 2] = ["messaging.chat_message", "messaging.chat_send"];
const GRANT_US: u64 = 365 * 24 * 3600 * 1_000_000;
const BEAT: Duration = Duration::from_millis(500);
const MAX_RECEIPTS: usize = 16;
const MAX_RECORDS: usize = 4096;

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

fn pins_messaging(pin: &TargetPin) -> bool {
    let wanted = CATALOG_SHA256.trim();
    pin.trusted_extension_catalog
        .iter()
        .flat_map(|p| std::iter::once(p).chain(p.additional.iter()))
        .chain(pin.trusted_extension_catalogs.iter().flatten())
        .any(|p| p.sha256 == wanted)
}

/// Newest first and bounded: only this source's receipts for this request.
fn receipts(records: &[Value], source: &str, request: &Value) -> Vec<Value> {
    records
        .iter()
        .rev()
        .take(MAX_RECORDS)
        .flat_map(|r| r["events"].as_array().into_iter().flatten().rev())
        .filter(|e| {
            e["source"] == source && e["kind"] == RECEIPT && &e["payload"]["request_id"] == request
        })
        .take(MAX_RECEIPTS)
        .map(|e| e["payload"].clone())
        .collect()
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
        // One long grant: replacing it raises the epoch, which discards every
        // queued unattempted event of this source.
        let expires = now.checked_add(self.grant_us).ok_or(Error::Invalid)?;
        send(
            &mut s,
            now,
            json!({"type":"grants","body":{"epoch":epoch,"entries":[{"coglet":self.config.owner,"operations":EVENTS,"resources":[],"expires":expires}],"correlation_id":"c".repeat(32)}}),
        )?;
        Ok(s)
    }

    /// Keep the session inside its inactivity bound and offer queued events to
    /// the owner. Only a closed session is replaced, because closing one
    /// discards what it had queued.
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

    /// Read-only and not retained: polling must not consume operator quota, and
    /// private bytes are not copied into the Store.
    fn reply(&self, request: &Request) -> crate::Result<Value> {
        let value = request.value();
        let permit = self
            .handler
            .authorize_private_export(
                &self.config.owner,
                &self.config.source,
                RECEIPT,
                &self.config.actor,
            )
            .map_err(|_| Error::Denied)?;
        let found = receipts(
            self.runtime
                .lock()
                .map_err(|_| Error::Unavailable)?
                .records(),
            &self.config.source,
            &value["params"]["request_id"],
        );
        self.handler
            .recheck_private_export(&permit)
            .map_err(|_| Error::Denied)?;
        Ok(
            json!({"version":"local-3","operation_id":value["operation_id"],"op":value["op"],
            "receipt":{"operation_id":value["operation_id"],"state":"applied","step":0,"error":null},
            "result":{"receipts":found},"error":null}),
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
                vec![EVENTS[0].into(), RECEIPT.into(), EVENTS[1].into()],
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
            // Dropping a session does not purge what it queued; disconnect does.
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

    /// Ends the source session, discarding its queued unattempted events.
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
