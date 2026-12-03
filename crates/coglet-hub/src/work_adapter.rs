//! ADR-0048/0051 bounded WorkRouter adapter service over the ordinary surface
//! protocol (spec/surface-protocol.md) toward an actual `cogletd` socket.
//!
//! This is a normal granted *surface* peer, never a direct callback into native
//! guest code and never a TrustedLocal/model path. Per role it
//! * negotiates `hello` / `capabilities` (the pinned intent catalog, SHA-256
//!   verified) / `grants` for the EXACT configured runtime coglet and only that
//!   role's operations (executor: event `intent.assign`, action
//!   `intent.complete`; origin: event `intent.report`, actions `intent.request`
//!   and `intent.cancel`);
//! * delivers `intent.assign` / `intent.report` as ordinary `event`s whose
//!   payload is exactly what the Store released under current authority
//!   (`work_router_assign` / `work_router_take_report`);
//! * consumes guest `act` messages. The action's `coglet` field is the
//!   runtime-stamped owner provenance: it must equal the configured coglet and
//!   the act's `grant_epoch` our negotiated epoch. Authority is NEVER taken from
//!   the payload: the Store re-checks the pinned authenticated [`Witness`]
//!   (`work_router_complete` / `work_router_admit_request` / `work_router_cancel`)
//!   and the pinned [`crate::work_router::WorkLink`].
//!
//! Each Store refusal becomes an explicit `accept{accepted:false}`; an accepted
//! action gets exactly one terminal `action.outcome` event. Pending state is
//! bounded ([`MAX_PENDING`]). Event sequence numbers must exceed the runtime's
//! durable per-source highwater, so a restarted adapter is constructed with the
//! recovered `start_seq`. Not here: private transport (still disabled), peering
//! polling, and any provider/model invocation.
use crate::{Error, Result, Store, memory_boundary::Witness, work_router::*};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    time::Duration,
};

/// Finite number of retained action replies (idempotent retries) and frame size.
pub const MAX_PENDING: usize = 256;
pub const MAX_FRAME: usize = 1 << 20;
const INTENT_CATALOG: &[u8] = include_bytes!("../../../spec/catalogs/intent.catalog.v1.json");
const INTENT_PIN: &str = include_str!("../../../spec/catalogs/intent.catalog.v1.sha256");

/// Message transport to the runtime. The production implementation is
/// [`UnixSurfaceLink`]; tests may substitute a hostile peer.
pub trait SurfaceLink {
    fn send(&mut self, message: &Value) -> Result<()>;
    /// `Ok(None)` on timeout/no message; closed or malformed input is an error.
    fn recv(&mut self, wait: Duration) -> Result<Option<Value>>;
}

/// Length-prefixed canonical-CBOR `surface-message` frames on a Unix socket.
#[cfg(unix)]
pub struct UnixSurfaceLink(pub std::os::unix::net::UnixStream);
#[cfg(unix)]
impl SurfaceLink for UnixSurfaceLink {
    fn send(&mut self, message: &Value) -> Result<()> {
        let raw = coglet_types_current::encode_typed("surface-message", message)
            .map_err(|_| Error::Invalid)?;
        if raw.len() > MAX_FRAME {
            return Err(Error::Full);
        }
        self.0
            .write_all(&(raw.len() as u32).to_be_bytes())
            .and_then(|_| self.0.write_all(&raw))
            .map_err(|_| Error::Unavailable)
    }
    fn recv(&mut self, wait: Duration) -> Result<Option<Value>> {
        self.0
            .set_read_timeout(Some(wait.max(Duration::from_millis(1))))
            .map_err(|_| Error::Unavailable)?;
        let mut head = [0u8; 4];
        match self.0.read(&mut head[..1]) {
            Ok(0) => return Err(Error::Unavailable),
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return Ok(None);
            }
            Err(_) => return Err(Error::Unavailable),
        }
        // A frame began: the remainder is bounded by a fixed deadline.
        self.0
            .set_read_timeout(Some(Duration::from_secs(5)))
            .map_err(|_| Error::Unavailable)?;
        self.0
            .read_exact(&mut head[1..])
            .map_err(|_| Error::Unavailable)?;
        let n = u32::from_be_bytes(head) as usize;
        if n > MAX_FRAME {
            return Err(Error::Full);
        }
        let mut raw = vec![0; n];
        self.0
            .read_exact(&mut raw)
            .map_err(|_| Error::Unavailable)?;
        coglet_types_current::decode_typed::<Value>("surface-message", &raw)
            .map(Some)
            .map_err(|_| Error::Invalid)
    }
}

pub struct AdapterConfig {
    pub role: WorkRole,
    /// Supervisor-bound `surface:<64 hex>` identity stamped on every event.
    pub surface: String,
    /// The one enrolled runtime coglet (executor consumer / Face origin).
    pub coglet: String,
    /// Authenticated runtime Witness for `coglet` on THIS router; must equal the
    /// pinned [`WorkLink`] witness or the Store refuses every mutation.
    pub witness: Witness,
    pub grant_expires: u64,
    /// First event sequence (> the runtime's durable highwater for `surface`).
    pub start_seq: u64,
}

struct Reply {
    accept: Value,
    outcome: Option<Value>,
}
pub struct WorkAdapter<L: SurfaceLink> {
    cfg: AdapterConfig,
    link: L,
    seq: u64,
    nonce: u64,
    epoch: Option<u64>,
    replies: BTreeMap<String, Reply>,
    /// `act`s the runtime dispatched before our readiness barrier returned.
    backlog: std::collections::VecDeque<Value>,
}

fn ops(role: WorkRole) -> (&'static [&'static str], &'static [&'static str]) {
    match role {
        WorkRole::Executor => (&["intent.assign"], &["intent.complete"]),
        WorkRole::Origin => (&["intent.report"], &["intent.request", "intent.cancel"]),
    }
}
fn error_of(e: &Error) -> Value {
    let (code, retryable) = match e {
        Error::Denied | Error::Unauthenticated | Error::Authority(_) => {
            ("permission_denied", false)
        }
        Error::Invalid | Error::Encoding(_) => ("invalid_argument", false),
        Error::Conflict(_) => ("conflict", false),
        Error::DeadlineExceeded => ("deadline_exceeded", false),
        Error::Full => ("resource_exhausted", true),
        _ => ("unavailable", true),
    };
    json!({"code":code,"message":"refused","retryable":retryable})
}

impl<L: SurfaceLink> WorkAdapter<L> {
    pub fn new(cfg: AdapterConfig, link: L) -> Result<Self> {
        if cfg.start_seq == 0
            || !cfg.surface.starts_with("surface:")
            || cfg.witness.target != cfg.coglet
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            seq: cfg.start_seq,
            cfg,
            link,
            nonce: 0,
            epoch: None,
            replies: BTreeMap::new(),
            backlog: Default::default(),
        })
    }
    fn corr(&mut self) -> String {
        self.nonce += 1;
        hex::encode(
            &Sha256::digest(format!(
                "work-adapter/{}/{}/{}",
                self.cfg.surface, self.cfg.coglet, self.nonce
            ))[..16],
        )
    }
    fn catalog() -> Result<Value> {
        if hex::encode(Sha256::digest(INTENT_CATALOG)) != INTENT_PIN.trim() {
            return Err(Error::Unavailable);
        }
        Ok(serde_json::from_slice(INTENT_CATALOG)?)
    }

    /// `hello` -> `hello_reply` -> `capabilities` -> `grants` -> readiness barrier.
    /// Grants cover only this role's operations for the exact configured coglet.
    pub fn negotiate(&mut self, clock: u64) -> Result<()> {
        let c = self.corr();
        self.link
            .send(&json!({"type":"hello","body":{"surface":self.cfg.surface,
            "offer":{"versions":["0.1"]},"clock":clock,"correlation_id":c}}))?;
        match self.link.recv(Duration::from_secs(5))? {
            Some(m) if m["type"] == "hello_reply" && m["body"]["selection"]["version"] == "0.1" => {
            }
            _ => return Err(Error::UnsupportedVersion),
        }
        let cat = Self::catalog()?;
        let mut entries = vec![];
        for (name, resources) in cat["entries"].as_object().ok_or(Error::Invalid)? {
            let mut e = json!({"name":name,"events":[],"reads":[],"actions":[],"exclusive":resources,"schemas":{}});
            for (op, spec) in cat["operations"].as_object().ok_or(Error::Invalid)? {
                if spec["entry"] != *name {
                    continue;
                }
                let dir = if spec["direction"] == "event" {
                    "events"
                } else {
                    "actions"
                };
                e[dir].as_array_mut().ok_or(Error::Invalid)?.push(json!(op));
                e["schemas"][op] = spec["input"].clone();
            }
            entries.push(e);
        }
        let c = self.corr();
        self.link.send(&json!({"type":"capabilities","body":{"revision":1,"clock":clock,"entries":entries,"correlation_id":c}}))?;
        let (events, actions) = ops(self.cfg.role);
        let granted: Vec<&str> = events.iter().chain(actions).copied().collect();
        let c = self.corr();
        self.link.send(&json!({"type":"grants","body":{"epoch":1,"entries":[{"coglet":self.cfg.coglet,
            "operations":granted,"resources":[],"expires":self.cfg.grant_expires}],"correlation_id":c}}))?;
        self.epoch = Some(1);
        // Barrier: a refused negotiation closes the socket before this returns.
        self.barrier(clock)
    }
    /// Health round trip: every earlier message has been admitted by the runtime
    /// (a refusal closes the socket first). `act`s seen meanwhile are retained.
    pub fn barrier(&mut self, clock: u64) -> Result<()> {
        let c = self.corr();
        self.link.send(&json!({"type":"health","body":{"state":"ready","clock":clock,"pending":0,"correlation_id":c}}))?;
        loop {
            match self.link.recv(Duration::from_secs(5))? {
                Some(m) if m["type"] == "health" && m["body"]["correlation_id"] == json!(c) => {
                    return Ok(());
                }
                Some(m) if m["type"] == "health" => {}
                Some(m) if m["type"] == "act" && self.backlog.len() < MAX_PENDING => {
                    self.backlog.push_back(m)
                }
                _ => return Err(Error::Unauthenticated),
            }
        }
    }

    fn event(&mut self, kind: &str, now: &WorkClock, payload: Value, corr: String) -> Result<()> {
        let seq = self.seq;
        self.link.send(
            &json!({"type":"event","body":{"source":self.cfg.surface,"kind":kind,
            "seq":seq,"logical_time":now.logical_us.ok_or(Error::DeadlineExceeded)?,
            "payload":payload,"correlation_id":corr}}),
        )?;
        self.seq += 1;
        Ok(())
    }
    /// Executor: release `intent.assign` through the Store (current authority
    /// checked BEFORE executor entry) and deliver it as an ordinary granted event.
    pub fn deliver_assign(
        &mut self,
        store: &mut Store,
        request: &str,
        authority_current: bool,
        now: &WorkClock,
    ) -> Result<()> {
        if self.cfg.role != WorkRole::Executor {
            return Err(Error::Denied);
        }
        let payload = store.work_router_assign(request, authority_current, now)?;
        self.event("intent.assign", now, payload, request.to_owned())
    }
    /// Origin: disclose the durable terminal report to the pinned Face runtime.
    pub fn deliver_report(
        &mut self,
        store: &mut Store,
        request: &str,
        authority_current: bool,
        now: &WorkClock,
    ) -> Result<Value> {
        if self.cfg.role != WorkRole::Origin {
            return Err(Error::Denied);
        }
        let report =
            store.work_router_take_report(&self.cfg.witness, request, authority_current, now)?;
        self.event("intent.report", now, report.clone(), request.to_owned())?;
        Ok(report)
    }

    fn apply(
        &self,
        store: &mut Store,
        capability: &str,
        args: &Value,
        now: &WorkClock,
    ) -> Result<()> {
        let w = &self.cfg.witness;
        match (self.cfg.role, capability) {
            (WorkRole::Executor, "intent.complete") => {
                store.work_router_complete(w, args, now).map(|_| ())
            }
            (WorkRole::Origin, "intent.request") => {
                store.work_router_admit_request(w, args, now).map(|_| ())
            }
            (WorkRole::Origin, "intent.cancel") => {
                store.work_router_cancel(w, args, now).map(|_| ())
            }
            _ => Err(Error::Denied),
        }
    }
    fn handle_act(&mut self, store: &mut Store, body: &Value, now: &WorkClock) -> Result<()> {
        let a = &body["action"];
        let (id, corr) = (
            a["id"].as_str().ok_or(Error::Invalid)?.to_owned(),
            a["correlation_id"]
                .as_str()
                .ok_or(Error::Invalid)?
                .to_owned(),
        );
        if let Some(r) = self.replies.get(&id) {
            // Identical retry: same terminal reply, no second Store mutation.
            let (accept, outcome) = (r.accept.clone(), r.outcome.clone());
            self.link.send(&json!({"type":"accept","body":accept}))?;
            if let Some(o) = outcome {
                self.event("action.outcome", now, o, corr)?;
            }
            return Ok(());
        }
        if self.replies.len() >= MAX_PENDING {
            return Err(Error::Full);
        }
        let result = (|| {
            // Runtime-stamped owner provenance + negotiated grant epoch; the
            // payload cannot choose either.
            if a["coglet"] != json!(self.cfg.coglet)
                || Some(body["grant_epoch"].as_u64().unwrap_or(0)) != self.epoch
            {
                return Err(Error::Denied);
            }
            let cap = a["capability"].as_str().ok_or(Error::Invalid)?;
            if !ops(self.cfg.role).1.contains(&cap) {
                return Err(Error::Denied);
            }
            self.apply(store, cap, &a["args"], now)
        })();
        let accept = match &result {
            Ok(()) => json!({"id":id,"correlation_id":corr,"accepted":true}),
            Err(e) => json!({"id":id,"correlation_id":corr,"accepted":false,"error":error_of(e)}),
        };
        let outcome = result
            .is_ok()
            .then(|| json!({"id":id,"correlation_id":corr,"status":"succeeded","result":{}}));
        self.replies.insert(
            id.clone(),
            Reply {
                accept: accept.clone(),
                outcome: outcome.clone(),
            },
        );
        self.link.send(&json!({"type":"accept","body":accept}))?;
        if let Some(mut o) = outcome {
            // `action.outcome` is an event payload carrying the action identity.
            o["status"] = json!("succeeded");
            self.event("action.outcome", now, o, corr)?;
        }
        Ok(())
    }
    /// Process up to `limit` runtime messages, waiting at most `wait` for the
    /// first. Returns the number of `act` messages handled. Anything other than
    /// `act`/`health` from the runtime fails closed.
    pub fn pump(
        &mut self,
        store: &mut Store,
        limit: usize,
        wait: Duration,
        now: impl Fn() -> WorkClock,
    ) -> Result<usize> {
        let (mut handled, mut wait) = (0, wait);
        for _ in 0..limit.min(MAX_PENDING) {
            let next = match self.backlog.pop_front() {
                Some(m) => Some(m),
                None => self.link.recv(wait)?,
            };
            match next {
                None => break,
                Some(m) if m["type"] == "act" => {
                    self.handle_act(store, &m["body"], &now())?;
                    handled += 1;
                }
                Some(m) if m["type"] == "health" => {}
                Some(_) => return Err(Error::Invalid),
            }
            wait = Duration::from_millis(1);
        }
        Ok(handled)
    }
    pub fn seq(&self) -> u64 {
        self.seq
    }
}
