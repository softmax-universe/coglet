//! Test-only adapter probe. NOT an installed/production WorkRouter service.
//! No restart custody, supervised runtime epoch mapping or private path proof.
//! Drives normal granted surface frames into real native daemon fixtures.
//! It is deliberately NOT exported by the hub library or installed in either
//! daemon. Only synthetic requests and short, explicitly supervised fixtures are
//! supported. The caller supplies fixture clocks; runtime/Store epoch mapping,
//! socket crash recovery and private disclosure are NOT implemented here.
//! Actions/correlations use the production durable Store ledger; that does NOT
//! qualify a serving supervisor or runtime epoch mapping. Do not promote this
//! harness to a production service.
//! Every first action binds the runtime-stamped coglet and grant epoch. Duplicate
//! action IDs stop the probe rather than pretending to reconcile a receipt.
use coglet_hub::{Error, Result, Store, memory_boundary::Witness, work_router::*};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::{Read, Write},
    time::Duration,
};

/// Finite number of first action IDs and maximum frame size.
pub const MAX_PENDING: usize = 256;
pub const MAX_FRAME: usize = 1 << 20;
const INTENT_CATALOG: &[u8] = include_bytes!("../../../../spec/catalogs/intent.catalog.v1.json");
const INTENT_PIN: &str = include_str!("../../../../spec/catalogs/intent.catalog.v1.sha256");

/// Message transport to the runtime. The production implementation is
/// [`UnixSurfaceLink`]; this module is test-only.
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
        // Match production Link: direct JSON-variant conversion prevents
        // serde_json arbitrary_precision feature unification from turning
        // integer fields into serde's private Number map on the CBOR wire.
        let raw = coglet_proto::wire::encode(message).map_err(|_| Error::Invalid)?;
        let value = coglet_types_current::decode_profile(&raw).map_err(|_| Error::Invalid)?;
        coglet_types_current::validate("surface-message", &value).map_err(|_| Error::Invalid)?;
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

pub struct WorkAdapterProbe<L: SurfaceLink> {
    cfg: AdapterConfig,
    link: L,
    seq: u64,
    nonce: u64,
    epoch: Option<u64>,
    seen: BTreeSet<String>,
    /// `act`s the runtime dispatched before our readiness barrier returned.
    backlog: std::collections::VecDeque<Value>,
}

fn ops(role: WorkRole) -> (&'static [&'static str], &'static [&'static str]) {
    match role {
        WorkRole::Executor => (&["intent.assign"], &["intent.complete"]),
        WorkRole::Origin => (&["intent.report"], &["intent.request", "intent.cancel"]),
    }
}
impl<L: SurfaceLink> WorkAdapterProbe<L> {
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
            seen: BTreeSet::new(),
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
        let payload =
            store.work_router_assign_for(&self.cfg.witness, request, authority_current, now)?;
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
        self.pin_store(store)?;
        let (corr, report) = store.work_adapter_disclose_report(
            &self.cfg.surface,
            &self.cfg.witness,
            request,
            authority_current,
            &AdapterNow {
                adapter_us: now.logical_us,
                work: *now,
            },
        )?;
        self.event("intent.report", now, report.clone(), corr)?;
        Ok(report)
    }

    fn pin_store(&self, store: &mut Store) -> Result<()> {
        store.work_adapter_pin_epoch(&AdapterEpoch {
            surface: self.cfg.surface.clone(),
            role: self.cfg.role,
            coglet: self.cfg.coglet.clone(),
            grant_epoch: self.epoch.ok_or(Error::Denied)?,
            expires_us: self.cfg.grant_expires,
            witness: WitnessPin::of(&self.cfg.witness),
        })
    }
    fn handle_act(&mut self, store: &mut Store, body: &Value, now: &WorkClock) -> Result<()> {
        self.pin_store(store)?;
        let a = &body["action"];
        let id = a["id"].as_str().ok_or(Error::Invalid)?.to_owned();
        let corr = a["correlation_id"]
            .as_str()
            .ok_or(Error::Invalid)?
            .to_owned();
        if a["coglet"] != json!(self.cfg.coglet)
            || Some(body["grant_epoch"].as_u64().unwrap_or(0)) != self.epoch
        {
            return Err(Error::Denied);
        }
        if self.seen.len() >= MAX_PENDING {
            return Err(Error::Full);
        }
        if !self.seen.insert(id.clone()) {
            return Err(Error::Conflict(0));
        }
        // Fixture ONLY: both clocks explicitly use the same sample here. This
        // is not production epoch discovery. Storage errors stop the probe;
        // they must never become a fabricated durable refusal/receipt.
        let result = store.work_adapter_act(
            &self.cfg.surface,
            &self.cfg.witness,
            body,
            &AdapterNow {
                adapter_us: now.logical_us,
                work: *now,
            },
        )?;
        self.link
            .send(&json!({"type":"accept","body":result.receipt}))?;
        if result.accepted && !result.replayed {
            self.event(
                "action.outcome",
                now,
                json!({"id":id,"correlation_id":corr,"status":"succeeded","result":{}}),
                corr,
            )?;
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
