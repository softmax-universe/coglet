//! Local operator APIs are deliberately separate from the frozen ALPN methods.
use crate::{Error, Result, Store, audit};
use coglet_proto::{
    authority::{Authority, AuthorityError, Grant},
    transport::{OperationHandler, RequestContext},
};
use iroh::EndpointId;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    future::Future,
    path::Path,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::Semaphore;
mod actions;
mod browser_work;
#[cfg(unix)]
pub mod console;
pub mod devices;
pub use devices::AuthorizedPeer;
/// Connection-scope grants whose expected generation is tracked per peer, as for
/// `hub.health`: (table, audit name).
pub(crate) use devices::connection_grant;
#[cfg(unix)]
mod observe;
#[cfg(unix)]
pub(crate) mod operator;
#[cfg(feature = "private-ownership-foundation")]
pub mod private_ownership;
#[cfg(all(test, feature = "private-ownership-foundation"))]
mod private_ownership_tests;
pub mod promotion;
mod realtime_publication;
#[cfg(unix)]
pub mod saga;
#[cfg(unix)]
mod sender;
#[cfg(test)]
mod tests;
pub mod turn;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EventGrant {
    pub source: String,
    pub kind: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ActionGrant {
    pub actor: String,
    pub ticket: Option<String>,
    pub capability: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Registration {
    pub coglet: String,
    pub device: String,
    pub grant_generation: u64,
    pub delegation: Value,
    pub events: Vec<EventGrant>,
    pub actions: Vec<ActionGrant>,
}
struct Liveness {
    since: Duration,
    accepted: Option<Duration>,
    sessions: std::collections::BTreeSet<u64>,
}
pub(crate) struct State {
    browser_work: Option<crate::work_router::browser_remote::BrowserRemote>,
    realtime_replies: Vec<realtime_publication::Binding>,
    elapsed: Arc<dyn Fn() -> Duration + Send + Sync>,
    presence_clock: Arc<dyn Fn() -> Option<crate::presence::MonotonicSample> + Send + Sync>,
    live: std::collections::BTreeMap<EndpointId, Liveness>,
    next_connection: u64,
    turns: Arc<turn::Telemetry>,
    console_targets: std::collections::BTreeSet<String>,
    console_events: std::collections::VecDeque<Value>,
    console_cursors: std::collections::BTreeMap<String, u64>,
    pub(crate) store: Store,
    authority: Authority,
    pub(crate) hub: EndpointId,
    clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    /// Random per-open identity of this monotonic clock (ADR-0047). A restart
    /// can never prove an older deadline, so unfinished observations fail.
    epoch: String,
}
#[derive(Default)]
pub(crate) struct DispatchFence {
    active: std::collections::BTreeSet<(String, String)>,
    revoked: std::collections::BTreeSet<EndpointId>,
    ended: std::collections::BTreeSet<(String, String)>,
}
#[derive(Clone)]
pub struct Kernel {
    turns: Arc<turn::Telemetry>,
    pub(crate) state: Arc<Mutex<State>>,
    pub(crate) blocking: Arc<Semaphore>,
    control: Arc<Semaphore>,
    dispatch: Arc<Semaphore>,
    #[cfg(unix)]
    control_dispatch: Arc<Semaphore>,
    #[cfg(unix)]
    probation: Arc<Semaphore>,
    boundary: Arc<Mutex<DispatchFence>>,
    changed: tokio::sync::watch::Sender<u64>,
    realtime: Option<Arc<dyn crate::realtime::RealtimeMinter>>,
    realtime_gate: Arc<crate::realtime::Gate>,
    mint_threads: Arc<Semaphore>,
    #[cfg(unix)]
    rpc_proxy: Option<crate::rpc_proxy::RpcProxyConfig>,
}
fn valid(rule: &str, value: &Value) -> bool {
    coglet_proto::wire::encode(value).is_ok_and(|bytes| {
        coglet_types::decode_profile(&bytes).is_ok_and(|v| coglet_types::validate(rule, &v).is_ok())
    })
}
impl State {
    fn record(&mut self, record: Value) -> Result<()> {
        let tx = self.store.db.transaction()?;
        audit(&tx, record)?;
        tx.commit()?;
        Ok(())
    }
    fn registration(&self, target: &str) -> Result<Registration> {
        let text = self
            .store
            .db
            .query_row(
                "SELECT config FROM registry WHERE target=?1",
                [target],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .ok_or(Error::Denied)?;
        Ok(serde_json::from_str(&text)?)
    }
    fn authorize(&self, peer: EndpointId, target: &str, method: &str) -> Result<Registration> {
        let r = self.registration(target)?;
        if r.device != peer.to_string() {
            return Err(Error::Denied);
        }
        self.authority.authorize(
            peer,
            method,
            Some(target),
            (self.clock)(),
            r.grant_generation,
        )?;
        let generation = r.delegation["statement"]["generation"]
            .as_u64()
            .ok_or(Error::Denied)?;
        let checked_time = std::cell::Cell::new(None);
        self.authority.authorize_delegation(
            self.hub,
            peer,
            target,
            method,
            || {
                let now = (self.clock)();
                checked_time.set(now);
                now
            },
            generation,
        )?;
        // Delegation verification samples after its blocking lookup/signature
        // work. Re-intersect the grant at THAT sample, not the earlier one.
        // Authority still owns both decisions; this is not a cached lease.
        self.authority.authorize(
            peer,
            method,
            Some(target),
            checked_time.get(),
            r.grant_generation,
        )?;
        Ok(r)
    }
    fn operation(
        &mut self,
        context: RequestContext,
        request: &Value,
        submitted: std::time::Instant,
    ) -> Result<Value> {
        if context.local != self.hub || !valid("hub-request", request) {
            return Err(Error::Invalid);
        }
        if context.deadline <= tokio::time::Instant::now() {
            return Err(Error::Full);
        }
        let method = request["method"].as_str().ok_or(Error::Invalid)?;
        let peer = context.peer;
        match method {
            "hub.enroll" => {
                // A pre-commit attempt record makes an interrupted enrollment recoverable
                // without ever storing the invite, including when the final audit fails.
                // Greatest served offer wins (2.2 > 2.1 > 2.0); no fallback for an
                // unserved offer. Checked before any attempt record or invite use.
                let selected =
                    coglet_proto::realtime::select(&request["params"]["offer"]["versions"])
                        .ok_or(Error::UnsupportedVersion)?;
                self.record(json!({"method":method,"peer":peer.to_string(),"operation_id":request["correlation_id"],"outcome":"attempt"}))?;
                self.authority
                    .enroll(peer, request["params"]["invite"].as_str())?;
                self.record(json!({"method":method,"peer":peer.to_string(),"operation_id":request["correlation_id"],"outcome":"enrolled"}))?;
                Ok(
                    json!({"selection":{"version":selected},"device":peer.to_string(),"hub":self.hub.to_string()}),
                )
            }
            "presence.get" | "presence.set" | "presence.request" => {
                let expected_cogent = format!("hub:{}", self.hub);
                let cogent = request["params"]["cogent"].as_str().ok_or(Error::Invalid)?;
                if cogent != expected_cogent {
                    return Err(Error::Denied);
                }
                let actor = request["context"]["actor"].as_str().ok_or(Error::Invalid)?;
                let ticket = request["context"]["ticket"].as_str();
                let generation: String = self
                    .store
                    .db
                    .query_row(
                        "SELECT generation FROM presence_peer_grants WHERE peer=?1 AND method=?2",
                        params![peer.to_string(), method],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or(Error::Denied)?;
                let generation: u64 = generation.parse().map_err(|_| Error::Denied)?;
                let scope = coglet_proto::authority::Scope {
                    actor: actor.to_owned(),
                    ticket: ticket.map(str::to_owned),
                };
                let grant = Grant {
                    method: method.to_owned(),
                    target: None,
                    expires: 0,
                    generation,
                };
                self.authority
                    .authorize_scope(peer, &scope, &grant, (self.clock)())?;
                let corr = request["correlation_id"].as_str().ok_or(Error::Invalid)?;
                match method {
                    "presence.get" => self.store.presence_get(&request["params"], actor, ticket),
                    "presence.set" => {
                        self.store
                            .presence_set(corr, &request["params"], actor, ticket)
                    }
                    "presence.request" => {
                        let claimed = request["params"]["coglet"].as_str().ok_or(Error::Invalid)?;
                        // Enforce runtime-stamped hosted-source binding: the
                        // requested coglet must be hosted on THIS authenticated
                        // peer AND match the authenticated source actor.
                        let hosted_device = self.store.presence_member_device(cogent, claimed)?;
                        if hosted_device.as_deref() != Some(&peer.to_string()) || actor != claimed {
                            return Err(Error::Denied);
                        }
                        let sample = (self.presence_clock)();
                        self.store.presence_request(
                            corr,
                            &request["params"],
                            actor,
                            ticket,
                            claimed,
                            sample.as_ref(),
                        )
                    }
                    _ => unreachable!(),
                }
            }
            "hub.events" => {
                let target = request["target"].as_str().ok_or(Error::Invalid)?;
                let r = self.authorize(peer, target, method)?;
                let events = request["params"]["events"]
                    .as_array()
                    .ok_or(Error::Invalid)?;
                for e in events {
                    let source = e["source"].as_str().ok_or(Error::Invalid)?;
                    let kind = e["kind"].as_str().ok_or(Error::Invalid)?;
                    // The overlay is rechecked inside admit_events' IMMEDIATE
                    // transaction. Permit reaching that check (or its retained
                    // batch receipt) without treating old registrations as leases.
                    let overlay_private = cfg!(feature = "private-ownership-foundation")
                        && kind.starts_with("speech.");
                    // Coglet action outcomes require retained action identity, added by the
                    // dispatch path. Everything else must be an explicitly owned surface.
                    if source == target && kind == "action.outcome" {
                        if !valid("action-outcome", &e["payload"]) {
                            return Err(Error::Denied);
                        }
                        let action_id = e["payload"]["id"].as_str().ok_or(Error::Denied)?;
                        let saved = self
                            .store
                            .db
                            .query_row(
                                "SELECT request,reply,attempted FROM deliveries WHERE target=?1 AND id=?2",
                                params![target, action_id],
                                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?,r.get::<_, i64>(2)?)),
                            )
                            .optional()?
                            .ok_or(Error::Denied)?;
                        let sent: Value = serde_json::from_str(&saved.0)?;
                        let admissible = match saved.1 {
                            Some(reply) => {
                                let reply: Value = serde_json::from_str(&reply)?;
                                reply["result"]["accepted"] == true
                                    || reply["result"]["state"] == "applied"
                                    // A locally retained uncertain observation is
                                    // not a runtime rejection. A matching outcome
                                    // can arrive reliably after receipt lookup failed.
                                    || (saved.2 != 0
                                        && reply["error"]["details"]["unknown_effect"] == true)
                            }
                            // The authenticated runtime can emit its outcome on a
                            // separate stream before the action-accept is observed.
                            None => saved.2 != 0,
                        };
                        if !admissible
                            || e["correlation_id"] != sent["params"]["action"]["correlation_id"]
                            || e["payload"]["correlation_id"] != e["correlation_id"]
                        {
                            return Err(Error::Denied);
                        }
                    } else if !source.starts_with("surface:")
                        || kind.starts_with("runtime.")
                        || (!overlay_private
                            && !r
                                .events
                                .iter()
                                .any(|g| g.source == source && g.kind == kind))
                    {
                        return Err(Error::Denied);
                    }
                }
                let offset = request["params"]["offset"].as_u64().ok_or(Error::Invalid)?;
                self.authorize(peer, target, method)?;
                let next = self.admit_turn_events(peer, target, offset, events, submitted)?;
                Ok(json!({"next_offset":next}))
            }
            "hub.health" => {
                let generation: String = self
                    .store
                    .db
                    .query_row(
                        "SELECT generation FROM health_grants WHERE peer=?1",
                        [peer.to_string()],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or(Error::Denied)?;
                self.authority.authorize(
                    peer,
                    method,
                    None,
                    (self.clock)(),
                    generation.parse().map_err(|_| Error::Denied)?,
                )?;
                if request["params"]["device"] != peer.to_string() {
                    return Err(Error::Denied);
                }
                for item in request["params"]["coglets"]
                    .as_array()
                    .ok_or(Error::Invalid)?
                {
                    let r = self.registration(item["coglet"].as_str().ok_or(Error::Invalid)?)?;
                    if r.device != peer.to_string() {
                        return Err(Error::Denied);
                    }
                }
                self.store.db.execute("INSERT INTO health(peer,metadata) VALUES(?1,?2) ON CONFLICT(peer) DO UPDATE SET metadata=excluded.metadata",params![peer.to_string(),serde_json::to_string(&request["params"])?])?;
                let now = (self.elapsed)();
                if let Some(live) = self.live.get_mut(&peer) {
                    live.accepted = Some(now);
                }
                Ok(json!({}))
            }
            "device.register" => self.register_device(peer, request),
            _ => Err(Error::Denied),
        }
    }
}
impl Kernel {
    pub fn open(
        root: impl AsRef<Path>,
        hub: EndpointId,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    ) -> Result<Self> {
        let start = std::time::Instant::now();
        Self::open_with_elapsed(root, hub, clock, Arc::new(move || start.elapsed()))
    }
    /// Trusted monotonic elapsed-clock injection; never use a peer's uptime here.
    pub fn open_with_elapsed(
        root: impl AsRef<Path>,
        hub: EndpointId,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        elapsed: Arc<dyn Fn() -> Duration + Send + Sync>,
    ) -> Result<Self> {
        let epoch = hex::encode(&iroh::SecretKey::generate().to_bytes()[..16]);
        let presence_elapsed = elapsed.clone();
        let presence_epoch = epoch.clone();
        let presence_clock = Arc::new(move || {
            Some(crate::presence::MonotonicSample {
                epoch: presence_epoch.clone(),
                ms: presence_elapsed().as_millis().min(u64::MAX as u128) as u64,
            })
        });
        Self::open_with_clocks(root, hub, clock, elapsed, presence_clock, epoch)
    }

    /// Trusted clock injection with explicit durable monotonic presence clock.
    pub fn open_with_presence_clock(
        root: impl AsRef<Path>,
        hub: EndpointId,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        presence_clock: Arc<dyn Fn() -> Option<crate::presence::MonotonicSample> + Send + Sync>,
    ) -> Result<Self> {
        let start = std::time::Instant::now();
        let elapsed = Arc::new(move || start.elapsed());
        let epoch = hex::encode(&iroh::SecretKey::generate().to_bytes()[..16]);
        Self::open_with_clocks(root, hub, clock, elapsed, presence_clock, epoch)
    }

    fn open_with_clocks(
        root: impl AsRef<Path>,
        hub: EndpointId,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        elapsed: Arc<dyn Fn() -> Duration + Send + Sync>,
        presence_clock: Arc<dyn Fn() -> Option<crate::presence::MonotonicSample> + Send + Sync>,
        epoch: String,
    ) -> Result<Self> {
        // Reject any old split entry (including dangling symlinks) before
        // creating a replacement database. Never silently lose enrollment.
        match std::fs::symlink_metadata(root.as_ref().join("authority.db")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(Error::SplitAuthority),
        }
        let store = Store::open(root.as_ref().join("kernel.db"))?;
        store.db.execute_batch("CREATE TABLE IF NOT EXISTS registry(target TEXT PRIMARY KEY, config TEXT NOT NULL); CREATE TABLE IF NOT EXISTS ended_tickets(actor TEXT, ticket TEXT, PRIMARY KEY(actor,ticket)); CREATE TABLE IF NOT EXISTS provisioning(target TEXT PRIMARY KEY, config TEXT NOT NULL); CREATE TABLE IF NOT EXISTS health_grants(peer TEXT PRIMARY KEY, generation TEXT NOT NULL); CREATE TABLE IF NOT EXISTS realtime_grants(peer TEXT PRIMARY KEY, generation TEXT NOT NULL); CREATE TABLE IF NOT EXISTS presence_peer_grants(peer TEXT NOT NULL, method TEXT NOT NULL, generation TEXT NOT NULL, PRIMARY KEY(peer,method)); CREATE TABLE IF NOT EXISTS health(peer TEXT PRIMARY KEY, metadata TEXT NOT NULL); CREATE TABLE IF NOT EXISTS deliveries(target TEXT, id TEXT, intent TEXT NOT NULL, request TEXT NOT NULL, attempted INTEGER NOT NULL DEFAULT 0, reply TEXT, PRIMARY KEY(target,id));")?;
        let authority = Authority::open(root.as_ref().join("kernel.db"))?;
        devices::initialize(&store.db)?;
        let initial_fence = devices::load_revoked(&store.db)?;
        #[cfg(unix)]
        sender::initialize(&store.db)?;
        let turns = Arc::new(turn::Telemetry::default());
        Ok(Self {
            turns: turns.clone(),
            state: Arc::new(Mutex::new(State {
                turns,
                browser_work: None,
                realtime_replies: Vec::new(),
                elapsed,
                presence_clock,
                live: Default::default(),
                next_connection: 0,
                console_targets: Default::default(),
                console_events: Default::default(),
                console_cursors: Default::default(),
                store,
                authority,
                hub,
                clock,
                epoch,
            })),
            blocking: Arc::new(Semaphore::new(8)),
            control: Arc::new(Semaphore::new(2)),
            dispatch: Arc::new(Semaphore::new(8)),
            #[cfg(unix)]
            control_dispatch: Arc::new(Semaphore::new(2)),
            #[cfg(unix)]
            probation: Arc::new(Semaphore::new(8)),
            boundary: Arc::new(Mutex::new(initial_fence)),
            changed: tokio::sync::watch::channel(0).0,
            realtime: None,
            realtime_gate: Default::default(),
            mint_threads: Arc::new(Semaphore::new(4)),
            #[cfg(unix)]
            rpc_proxy: None,
        })
    }
    async fn work<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut State) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let permit = self
            .blocking
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::Full)?;
        let state = self.state.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut state = state.lock().map_err(|_| Error::Denied)?;
            f(&mut state)
        })
        .await
        .map_err(|_| Error::Denied)?
    }
    pub async fn open_window(&self, duration: Duration) -> Result<()> {
        self.work(move |s| Ok(s.authority.open_window(duration)?))
            .await
    }
    pub async fn invite(
        &self,
        peer: EndpointId,
        ttl: Duration,
        grants: Vec<Grant>,
    ) -> Result<String> {
        self.configure_invite(peer, grants, move |authority, grants| {
            Ok(authority.issue_invite(peer, ttl, grants)?)
        })
        .await
    }
    /// Trusted local fixture provisioning only, gated out of default builds.
    #[cfg(feature = "test-controls")]
    pub async fn test_invite(
        &self,
        peer: EndpointId,
        secret: String,
        ttl: Duration,
        grants: Vec<Grant>,
    ) -> Result<()> {
        self.configure_invite(peer, grants, move |authority, grants| {
            Ok(authority.test_issue_invite(peer, &secret, ttl, grants)?)
        })
        .await
    }
    /// Close the real enrollment window for a local negative fixture.
    #[cfg(feature = "test-controls")]
    pub async fn test_close_window(&self) -> Result<()> {
        self.work(|s| Ok(s.authority.close_window()?)).await
    }
    async fn configure_invite<T: Send + 'static>(
        &self,
        peer: EndpointId,
        grants: Vec<Grant>,
        issue: impl FnOnce(&Authority, Vec<Grant>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.work(move |s| {
            let tracked: Vec<_> = grants
                .iter()
                .filter(|g| g.target.is_none())
                .filter_map(|g| connection_grant(&g.method).map(|t| (t, g)))
                .collect();
            for (t, _) in &tracked {
                if tracked.iter().filter(|(u, _)| u.0 == t.0).count() > 1 {
                    return Err(Error::Invalid);
                }
            }
            for ((table, _), g) in &tracked {
                let previous: Option<String> = s.store.db.query_row(&format!("SELECT generation FROM {table} WHERE peer=?1"),[peer.to_string()],|r|r.get(0)).optional()?;
                if previous.is_some_and(|p|p!=g.generation.to_string()) { return Err(Error::Conflict(0)); }
            }
            let invite=issue(&s.authority, grants.clone())?;
            if !tracked.is_empty() {
                let tx=s.store.db.transaction()?;
                for ((table, name), g) in &tracked {
                    tx.execute(&format!("INSERT OR IGNORE INTO {table} VALUES(?1,?2)"),params![peer.to_string(),g.generation.to_string()])?;
                    audit(&tx,json!({"method":format!("operator.{name}_grant"),"peer":peer.to_string(),"generation":g.generation,"outcome":"configured"}))?;
                }
                tx.commit()?;
            }
            let presence_grants: Vec<_> = grants
                .iter()
                .filter(|g| g.method.starts_with("presence.") && g.target.is_none())
                .collect();
            if !presence_grants.is_empty() {
                let tx = s.store.db.transaction()?;
                for g in presence_grants {
                    tx.execute(
                        "INSERT OR REPLACE INTO presence_peer_grants(peer, method, generation) VALUES(?1,?2,?3)",
                        params![peer.to_string(), g.method, g.generation.to_string()],
                    )?;
                }
                tx.commit()?;
            }
            Ok(invite)
        })
            .await
    }
    /// Local transport adapter: token prevents an old connection closing a replacement.
    pub async fn transport_connected(&self, peer: EndpointId) -> Result<u64> {
        self.work(move |s| {
            s.next_connection = s.next_connection.checked_add(1).ok_or(Error::Full)?;
            let id = s.next_connection;
            let now = (s.elapsed)();
            let live = s.live.entry(peer).or_insert_with(|| Liveness {
                since: now,
                accepted: None,
                sessions: Default::default(),
            });
            if live.sessions.is_empty() {
                live.since = now;
                live.accepted = None;
            }
            live.sessions.insert(id);
            Ok(id)
        })
        .await
    }
    pub async fn transport_disconnected(&self, peer: EndpointId, connection: u64) -> Result<()> {
        // Reserved bounded control capacity, not fail-fast bulk admission. Losing
        // cleanup under saturation would keep a dead transport live indefinitely.
        let permit = self
            .control
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| Error::Denied)?;
        let state = self.state.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut s = state.lock().map_err(|_| Error::Denied)?;
            if let Some(live) = s.live.get_mut(&peer) {
                live.sessions.remove(&connection);
            }
            Ok(())
        })
        .await
        .map_err(|_| Error::Denied)?
    }
    pub async fn revoke_peer(&self, peer: EndpointId) -> Result<()> {
        let boundary = self.boundary.clone();
        let changed = self.changed.clone();
        self.work(move|s| {
            // Serialize revocation with each synchronous transport poll (never an entire wait);
            // no request can write post-commit, while already sent effects remain unknown.
            let mut fence = boundary.lock().map_err(|_| Error::Denied)?;
            s.record(json!({"method":"operator.revoke_peer","peer":peer.to_string(),"outcome":"requested"}))?;
            s.authority.configure_local(|_| -> Result<()> {
                let tx = s.store.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                Authority::revoke_peer_in(&tx, peer)?;
                tx.execute("DELETE FROM presence_peer_grants WHERE peer=?1", params![peer.to_string()])?;
                devices::revoke_in(&tx, peer)?;
                crate::mail_routing::revoke_all_for_peer_in(&tx, &peer.to_string())?;
                crate::operator::private::attach_purge_authority_in(&tx, &peer.to_string(), None, None)?;
                audit(&tx, json!({"method":"operator.revoke_peer","peer":peer.to_string(),"outcome":"applied"}))?;
                tx.commit()?;
                Ok(())
            })?;
            fence.revoked.insert(peer);
            changed.send_modify(|v| *v = v.wrapping_add(1));
            Ok(())
        }).await
    }
    pub async fn register(&self, r: Registration) -> Result<()> {
        self.work(move|s| {
            if !valid("coglet-id",&json!(r.coglet)) || r.events.len()>256 || r.actions.len()>256 || r.events.iter().any(|g|!valid("surface-id",&json!(g.source))||!valid("capability-name",&json!(g.kind))||g.kind.starts_with("runtime.")) || r.actions.iter().any(|g| !valid("source-id",&json!(g.actor)) || !valid("capability-name",&json!(g.capability)) || g.ticket.as_ref().is_some_and(|t| !valid("correlation-id",&json!(t)))) { return Err(Error::Invalid); }
            let device=r.device.parse().map_err(|_|Error::Invalid)?;
            // Reject malformed/expired initial intent before reserving its identity.
            // Use the shared verifier; Authority remains the sole persistent binding.
            coglet_proto::signing::delegation_methods(&r.delegation,&r.coglet[7..],(s.clock)()).map_err(|_|Error::Denied)?;
            let statement=&r.delegation["statement"];
            if statement["hub"]!=s.hub.to_string() || statement["device"]!=r.device || statement["coglet"]!=r.coglet || !(s.clock)().zip(statement["expires"].as_u64()).is_some_and(|(now,expiry)|now<expiry) {return Err(Error::Denied);}
            // A byte-identical immutable retry is not a new ownership claim.
            // In particular it must not reacquire a source transferred away.
            let previous=s.store.db.query_row("SELECT config FROM registry WHERE target=?1",[&r.coglet],|row|row.get::<_,String>(0)).optional()?;
            if let Some(previous)=previous { return if serde_json::from_str::<Registration>(&previous)?==r { Ok(()) } else { Err(Error::Conflict(0)) }; }
            #[cfg(feature = "private-ownership-foundation")]
            s.store.private_registration_guard(&r)?;
            // Initial local speech ownership is exclusive, not a subscription.
            // Pending intents reserve it too, so a failed registration cannot
            // race another coglet into widening private owner-unicast visibility.
            let mut q=s.store.db.prepare("SELECT config FROM registry UNION ALL SELECT config FROM provisioning")?;
            for config in q.query_map([],|row|row.get::<_,String>(0))? {
                let other:Registration=serde_json::from_str(&config?)?;
                if other.coglet != r.coglet && other.events.iter().any(|g|g.kind.starts_with("speech.") && r.events.iter().any(|wanted|wanted.kind.starts_with("speech.") && wanted.source==g.source)) {return Err(Error::Denied);}
            }
            drop(q);
            // Cross-database provisioning is a recoverable two-phase local operation.
            // Persist exact intent plus audit BEFORE touching Authority. Only a final
            // registry commit enables use; identical retries repair either crash gap.
            // A pending intent can never be substituted by a different configuration.
            let pending=s.store.db.query_row("SELECT config FROM provisioning WHERE target=?1",[&r.coglet],|row|row.get::<_,String>(0)).optional()?;
            if let Some(pending)=pending {
                if serde_json::from_str::<Registration>(&pending)?!=r {return Err(Error::Conflict(0));}
            } else {
                let tx=s.store.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                #[cfg(feature = "private-ownership-foundation")]
                Store::private_registration_guard_in(&tx,&r)?;
                tx.execute("INSERT INTO provisioning VALUES(?1,?2)",params![r.coglet,serde_json::to_string(&r)?])?;
                audit(&tx,json!({"method":"operator.register","target":r.coglet,"peer":r.device,"outcome":"prepared"}))?;
                tx.commit()?;
            }
            s.authority.accept_delegation(s.hub,device,&r.coglet,&r.delegation,|| (s.clock)())?;
            let tx=s.store.db.transaction()?;
            tx.execute("INSERT INTO registry VALUES(?1,?2)",params![r.coglet,serde_json::to_string(&r)?])?;
            tx.execute("DELETE FROM provisioning WHERE target=?1",[&r.coglet])?;
            audit(&tx,json!({"method":"operator.register","target":r.coglet,"peer":r.device,"outcome":"registered"}))?;
            #[cfg(feature = "private-ownership-foundation")]
            Store::private_registration_admit(&tx,&r)?;
            tx.commit()?; Ok(())
        }).await
    }
    /// Explicit local operator approval to recover a pending registration with a
    /// fresh, strictly higher delegation generation. Policy/device cannot change.
    /// Never call automatically merely because a different signed proof arrived.
    pub async fn recover_registration(&self, r: Registration) -> Result<()> {
        self.work(move |s| {
            #[cfg(feature = "private-ownership-foundation")]
            s.store.private_registration_guard(&r)?;
            let pending: String = s.store.db.query_row("SELECT config FROM provisioning WHERE target=?1",[&r.coglet],|row|row.get(0)).optional()?.ok_or(Error::Denied)?;
            let old: Registration = serde_json::from_str(&pending)?;
            let mut same_policy = r.clone();
            same_policy.delegation = old.delegation.clone();
            if same_policy != old || !r.delegation["statement"]["generation"].as_u64().zip(old.delegation["statement"]["generation"].as_u64()).is_some_and(|(new, old)| new > old) {
                return Err(Error::Denied);
            }
            coglet_proto::signing::delegation_methods(&r.delegation,&r.coglet[7..],(s.clock)()).map_err(|_|Error::Denied)?;
            let statement = &r.delegation["statement"];
            if statement["hub"]!=s.hub.to_string() || statement["device"]!=r.device || statement["coglet"]!=r.coglet || !(s.clock)().zip(statement["expires"].as_u64()).is_some_and(|(now,expiry)|now<expiry) {return Err(Error::Denied);}
            // Separate immutable approval survives a second crash without rewriting
            // the original intent or asking Authority to accept an implicit replace.
            s.store.db.execute_batch("CREATE TABLE IF NOT EXISTS provisioning_recovery(target TEXT PRIMARY KEY, config TEXT NOT NULL)")?;
            let approved: Option<String> = s.store.db.query_row("SELECT config FROM provisioning_recovery WHERE target=?1",[&r.coglet],|row|row.get(0)).optional()?;
            let needs_approval = match approved {
                Some(approved) => {
                    let approved: Registration = serde_json::from_str(&approved)?;
                    if approved == r { false } else {
                        if !r.delegation["statement"]["generation"].as_u64().zip(approved.delegation["statement"]["generation"].as_u64()).is_some_and(|(new, old)| new > old) { return Err(Error::Conflict(0)); }
                        true
                    }
                }
                None => true,
            };
            if needs_approval {
                let tx=s.store.db.transaction()?;
                tx.execute("INSERT INTO provisioning_recovery VALUES(?1,?2) ON CONFLICT(target) DO UPDATE SET config=excluded.config",params![r.coglet,serde_json::to_string(&r)?])?;
                audit(&tx,json!({"method":"operator.recover_registration","target":r.coglet,"peer":r.device,"generation":statement["generation"],"outcome":"approved"}))?;
                tx.commit()?;
            }
            let device=r.device.parse().map_err(|_|Error::Invalid)?;
            // Identical accepted replacement is restart recovery, not another
            // generation increment. Otherwise only strict operator replace can win.
            if s.authority.accept_delegation(s.hub,device,&r.coglet,&r.delegation,|| (s.clock)()).is_err() {
                s.authority.replace_delegation(s.hub,device,&r.coglet,&r.delegation,|| (s.clock)())?;
            }
            let tx=s.store.db.transaction()?;
            tx.execute("INSERT INTO registry VALUES(?1,?2)",params![r.coglet,serde_json::to_string(&r)?])?;
            tx.execute("DELETE FROM provisioning WHERE target=?1",[&r.coglet])?;
            tx.execute("DELETE FROM provisioning_recovery WHERE target=?1",[&r.coglet])?;
            audit(&tx,json!({"method":"operator.recover_registration","target":r.coglet,"peer":r.device,"outcome":"registered"}))?;
            #[cfg(feature = "private-ownership-foundation")]
            Store::private_registration_admit(&tx,&r)?;
            tx.commit()?;
            Ok(())
        }).await
    }
    /// Local trusted runtime only. No remote debug/export authority is implied.
    pub async fn events(&self, target: &str) -> Result<Vec<Value>> {
        let target = target.to_owned();
        self.work(move |s| s.store.pending_events(&target)).await
    }
    /// Trusted local consumer only: stable delivery tokens scoped to this target.
    /// This API must not be exposed as an unauthenticated remote debug endpoint.
    pub async fn event_deliveries(&self, target: &str) -> Result<Vec<(i64, Value)>> {
        let target = target.to_owned();
        self.work(move |s| s.store.event_deliveries(&target)).await
    }
    /// Call only after the consumer durably commits processing through this token.
    pub async fn ack_events(&self, target: &str, through: i64) -> Result<()> {
        let target = target.to_owned();
        self.work(move |s| s.store.ack_events(&target, through))
            .await
    }
    /// Trusted local operator API: provision actor/ticket scope for presence
    /// relay intersection on `Authority`.
    pub async fn provision_presence_scope(
        &self,
        peer: EndpointId,
        scope: coglet_proto::authority::Scope,
        grant: Grant,
    ) -> Result<()> {
        self.work(move |s| {
            s.authority.provision_scope(peer, &scope, &grant)?;
            Ok(())
        })
        .await
    }

    /// Trusted local operator API: initialize this hub's cogent presence state.
    pub async fn presence_init_cogent(
        &self,
        attention: String,
        owner_actor: String,
        members: Vec<crate::presence::PresenceMember>,
        config: crate::presence::PresenceConfig,
    ) -> Result<Value> {
        self.work(move |s| {
            let cogent = format!("hub:{}", s.hub);
            s.store
                .presence_init_cogent(&cogent, &attention, &owner_actor, &members, config)
        })
        .await
    }
    pub async fn presence_grant(
        &self,
        actor: String,
        ticket: Option<String>,
        permission: String,
    ) -> Result<()> {
        self.work(move |s| {
            let cogent = format!("hub:{}", s.hub);
            s.store
                .presence_grant(&cogent, &actor, ticket.as_deref(), &permission)
        })
        .await
    }
    pub async fn presence_revoke_grant(
        &self,
        actor: String,
        ticket: Option<String>,
        permission: String,
    ) -> Result<()> {
        self.work(move |s| {
            let cogent = format!("hub:{}", s.hub);
            s.store
                .presence_revoke_grant(&cogent, &actor, ticket.as_deref(), &permission)
        })
        .await
    }

    pub async fn presence_pending_outbox(
        &self,
    ) -> Result<Vec<crate::presence::PresenceOutboxEntry>> {
        self.work(|s| {
            let cogent = format!("hub:{}", s.hub);
            s.store.presence_pending_outbox(&cogent)
        })
        .await
    }

    pub async fn presence_ack_outbox(&self, notification_id: String) -> Result<bool> {
        self.work(move |s| s.store.presence_ack_outbox(&notification_id))
            .await
    }

    pub async fn audit(&self) -> Result<Vec<Value>> {
        self.work(|s| s.store.audit()).await
    }
    /// Explicit local operator snapshot: metadata only, no event payloads or prompts.
    pub async fn status(&self) -> Result<Value> {
        self.work(|s| {
            let mut query=s.store.db.prepare("SELECT config FROM registry ORDER BY target")?;
            let configs=query.query_map([],|r|r.get::<_,String>(0))?.collect::<std::result::Result<Vec<_>,_>>()?;
            let coglets=configs.into_iter().map(|r| { let r:Registration=serde_json::from_str(&r)?; Ok(json!({"coglet":r.coglet,"device":r.device,"events":r.events,"actions":r.actions})) }).collect::<Result<Vec<_>>>()?;
            let mut devices=std::collections::BTreeMap::<String,Value>::new();
            for r in &coglets {devices.insert(r["device"].as_str().ok_or(Error::Invalid)?.to_owned(),Value::Null);}
            let mut q=s.store.db.prepare("SELECT peer,metadata FROM health ORDER BY peer")?;
            for row in q.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))? {
                let (peer,text)=row?;devices.insert(peer,serde_json::from_str(&text)?);
            }
            for peer in s.live.keys() {devices.entry(peer.to_string()).or_insert(Value::Null);}
            let now=(s.elapsed)();
            let devices=devices.into_iter().map(|(peer,metadata)| {
                let live=peer.parse::<EndpointId>().ok().and_then(|p|s.live.get(&p));
                let age=live.and_then(|l|l.accepted).map(|t|now.saturating_sub(t).as_millis().min(u64::MAX as u128) as u64);
                let state=match live {
                    Some(l) if !l.sessions.is_empty()=>if now.saturating_sub(l.accepted.unwrap_or(l.since))>Duration::from_secs(30) {"degraded"} else {"connected"},
                    _=>"disconnected",
                };
                json!({"device":peer,"state":state,"last_health_age_ms":age,"health":metadata})
            }).collect::<Vec<_>>();
            Ok(json!({"hub":s.hub.to_string(),"coglets":coglets,"devices":devices}))
        }).await
    }
}
impl State {
    /// Exact `(peer, hub.realtime_token, null)` grant with expiry and generation.
    /// Returns the trusted Unix time used for expiry decisions.
    fn authorize_realtime(&self, peer: EndpointId, original: Option<u64>) -> Result<(u64, u64)> {
        let generation: String = self
            .store
            .db
            .query_row(
                "SELECT generation FROM realtime_grants WHERE peer=?1",
                [peer.to_string()],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::Denied)?;
        let generation = generation.parse().map_err(|_| Error::Denied)?;
        if original.is_some_and(|g| g != generation) {
            return Err(Error::Denied);
        }
        let now = (self.clock)().ok_or(Error::Denied)?;
        self.authority.authorize(
            peer,
            coglet_proto::realtime::METHOD,
            None,
            Some(now),
            generation,
        )?;
        Ok((now, generation))
    }
}
struct RealtimeSecretAccess {
    state: Arc<Mutex<State>>,
    boundary: Arc<Mutex<DispatchFence>>,
    context: RequestContext,
    generation: u64,
}
impl crate::realtime::SecretAccess for RealtimeSecretAccess {
    fn with_secret(
        &self,
        access: &mut dyn FnMut(u64) -> std::result::Result<(), crate::realtime::MintError>,
    ) -> std::result::Result<u64, crate::realtime::MintError> {
        use crate::realtime::MintError::PermissionDenied;
        let s = self.state.lock().map_err(|_| PermissionDenied)?;
        let fence = self.boundary.lock().map_err(|_| PermissionDenied)?;
        let current = || {
            if self.context.local != s.hub
                || fence.revoked.contains(&self.context.peer)
                || self.context.deadline <= tokio::time::Instant::now()
            {
                return Err(PermissionDenied);
            }
            let (now, _) = s
                .authorize_realtime(self.context.peer, Some(self.generation))
                .map_err(|_| PermissionDenied)?;
            if self.context.deadline <= tokio::time::Instant::now() {
                return Err(PermissionDenied);
            }
            Ok(now)
        };
        access(current()?)?;
        // Keep State -> boundary custody through the actual bounded host read,
        // but never through provider HTTP. Resample expiry and token-policy time.
        current()
    }
}
impl Kernel {
    /// Install trusted host realtime policy (ADR-0050). Without it every request
    /// from a granted peer fails `unavailable`; an ungranted peer is still denied.
    pub fn with_realtime(mut self, minter: Arc<dyn crate::realtime::RealtimeMinter>) -> Self {
        self.realtime = Some(minter);
        self
    }
    /// Install optional local Unix-socket RPC proxy for `hub.rpc`. Without it every
    /// request from a granted peer fails `unavailable`; ungranted peers are denied.
    #[cfg(unix)]
    pub fn with_rpc_proxy(mut self, config: crate::rpc_proxy::RpcProxyConfig) -> Result<Self> {
        config.validate().map_err(|_| Error::Invalid)?;
        self.rpc_proxy = Some(config);
        Ok(self)
    }
    #[cfg(unix)]
    async fn rpc_proxy(&self, context: RequestContext, request: Value) -> Value {
        let id = request["correlation_id"].clone();
        let peer = context.peer;
        let config = self.rpc_proxy.clone();
        let boundary = self.boundary.clone();
        let first_context = context.clone();
        let first_request = request.clone();
        let authorized = self
            .work(move |s| {
                if first_context.local != s.hub
                    || coglet_proto::rpc::check_request(&first_request).is_err()
                {
                    return Err(Error::Invalid);
                }
                if first_context.deadline <= tokio::time::Instant::now() {
                    return Err(Error::DeadlineExceeded);
                }
                let fence = boundary.lock().map_err(|_| Error::Denied)?;
                if fence.revoked.contains(&peer) {
                    return Err(Error::Denied);
                }
                drop(fence);
                let generation: String = s
                    .store
                    .db
                    .query_row(
                        "SELECT generation FROM rpc_grants WHERE peer=?1",
                        [peer.to_string()],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or(Error::Denied)?;
                let generation: u64 = generation.parse().map_err(|_| Error::Denied)?;
                s.authority.authorize(
                    peer,
                    coglet_proto::rpc::METHOD,
                    None,
                    (s.clock)(),
                    generation,
                )?;
                let identity = s.resolve_peer_identity(peer)?;
                let config = config.ok_or(Error::Unavailable)?;
                if !config.allowed_roles.is_empty() {
                    let role_ok = identity
                        .as_ref()
                        .is_some_and(|p| config.allowed_roles.iter().any(|r| r == &p.role));
                    if !role_ok {
                        return Err(Error::Denied);
                    }
                }
                Ok((identity, config))
            })
            .await;
        let (identity, config) = match authorized {
            Ok(v) => v,
            Err(error) => return failure(id, error),
        };
        let remaining = context
            .deadline
            .saturating_duration_since(tokio::time::Instant::now());
        let timeout = remaining.min(Duration::from_millis(config.timeout_ms));
        if timeout.is_zero() {
            return failure(id, Error::DeadlineExceeded);
        }
        let payload = json!({
            "peer": peer.to_string(),
            "node_id": identity.as_ref().map(|p| p.node_id.as_str()),
            "role": identity.as_ref().map(|p| p.role.as_str()),
            "name": identity.as_ref().map(|p| p.name.as_str()),
            "correlation_id": id,
            "op": request["params"]["op"],
            "args": request["params"].get("args").cloned().unwrap_or_else(|| json!({})),
        });
        let forwarded = crate::rpc_proxy::forward(&config, &payload, timeout).await;
        if self.is_peer_revoked(peer) {
            return failure(id, Error::Denied);
        }
        if context.deadline <= tokio::time::Instant::now() {
            return failure(id, Error::DeadlineExceeded);
        }
        match forwarded {
            Ok(response) => match crate::rpc_proxy::decode_backend_response(id.clone(), response) {
                Ok(frame) => frame,
                Err(error) => failure(id, error),
            },
            Err(crate::rpc_proxy::ForwardError::Timeout) => failure(id, Error::DeadlineExceeded),
            Err(crate::rpc_proxy::ForwardError::PayloadTooLarge) => failure(id, Error::Full),
            Err(crate::rpc_proxy::ForwardError::Unavailable) => failure(id, Error::Unavailable),
        }
    }
    /// authorize -> admit -> audit attempt -> guarded secret read (bounded worker)
    /// -> provider (no kernel lock) -> re-authorize -> audit outcome.
    /// The token is never persisted or audited.
    async fn realtime_token(&self, context: RequestContext, request: Value) -> Result<Value> {
        let peer = context.peer;
        let route = request["params"]["route"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let id = request["correlation_id"].clone();
        let (minter, gate) = (self.realtime.clone(), self.realtime_gate.clone());
        let (first_route, first_id, first_request) = (route.clone(), id.clone(), request);
        let first_context = context.clone();
        let (generation, slot, minter) = self
            .work(move |s| {
                if first_context.local != s.hub || !valid("hub-request", &first_request) {
                    return Err(Error::Invalid);
                }
                if first_context.deadline <= tokio::time::Instant::now() {
                    return Err(Error::Full);
                }
                // Authorization precedes any configuration disclosure or secret read.
                let (_, generation) = s.authorize_realtime(peer, None)?;
                let minter = minter
                    .filter(|m| m.has_route(&first_route))
                    .ok_or(Error::Unavailable)?;
                let slot = gate.admit(&peer.to_string()).ok_or(Error::Full)?;
                s.record(json!({"method":coglet_proto::realtime::METHOD,"peer":peer.to_string(),"route":first_route,"operation_id":first_id,"outcome":"attempt"}))?;
                Ok((generation, slot, minter))
            })
            .await?;
        let permit = self
            .mint_threads
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::Full)?;
        let mint_route = route.clone();
        let secret_access = RealtimeSecretAccess {
            state: self.state.clone(),
            boundary: self.boundary.clone(),
            context: context.clone(),
            generation,
        };
        let minted = tokio::task::spawn_blocking(move || {
            let (_permit, _slot) = (permit, slot);
            minter.mint_guarded(&mint_route, &secret_access)
        })
        .await
        .unwrap_or(Err(crate::realtime::MintError::Unavailable));
        self.work(move |s| {
            let base = json!({"method":coglet_proto::realtime::METHOD,"peer":peer.to_string(),"route":route,"operation_id":id});
            let note = |s: &mut State, outcome: &str, extra: Value| -> Result<()> {
                let mut record = base.clone();
                record["outcome"] = json!(outcome);
                if !extra.is_null() {
                    record["expires_at"] = extra;
                }
                s.record(record)
            };
            // A grant revoked or expired during the provider call must not disclose.
            let now = match s.authorize_realtime(peer, Some(generation)) {
                Ok((now, _)) if context.deadline > tokio::time::Instant::now() => now,
                _ => { let _ = note(s, "denied", Value::Null); return Err(Error::Denied); }
            };
            match minted {
                Ok(result) if valid("hub-realtime-token-result", &result)
                    && result["expires_at"].as_u64().is_some_and(|end| now < end) => {
                    // Disclosure requires its audit to commit first.
                    note(s, "minted", result["expires_at"].clone())?;
                    s.realtime_replies.retain(|b| b.live());
                    if s.realtime_replies.len() >= 256 { return Err(Error::Full); }
                    s.realtime_replies.push(realtime_publication::Binding::new(&context, generation, result["expires_at"].as_u64().ok_or(Error::Denied)?));
                    Ok(result)
                }
                Ok(_) => {
                    note(s, "failed", Value::Null)?;
                    Err(Error::Unavailable)
                }
                Err(e) => {
                    note(s, "failed", Value::Null)?;
                    Err(match e {
                        crate::realtime::MintError::PermissionDenied => Error::Denied,
                        crate::realtime::MintError::ResourceExhausted => Error::Full,
                        crate::realtime::MintError::Unavailable => Error::Unavailable,
                    })
                }
            }
        })
        .await
    }
}
impl OperationHandler for Kernel {
    fn publication(
        &self,
        context: &RequestContext,
        request: &Value,
        _reply: &Value,
    ) -> Option<Arc<dyn coglet_proto::transport::ReplyPublication>> {
        (request["method"] == coglet_proto::realtime::METHOD).then(|| {
            Arc::new(realtime_publication::Publication {
                changed: self.changed.subscribe(),
                state: self.state.clone(),
                boundary: self.boundary.clone(),
                context: context.clone(),
            }) as Arc<dyn coglet_proto::transport::ReplyPublication>
        })
    }
    fn handle<'a>(
        &'a self,
        context: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        let submitted = std::time::Instant::now();
        Box::pin(async move {
            let id = request["correlation_id"].clone();
            if request["method"] == coglet_proto::rpc::METHOD {
                #[cfg(unix)]
                {
                    return self.rpc_proxy(context, request).await;
                }
                #[cfg(not(unix))]
                {
                    return failure(id, Error::Unavailable);
                }
            }
            let result = if request["method"] == coglet_proto::realtime::METHOD {
                self.realtime_token(context, request).await
            } else {
                self.work(move |s| s.operation(context, &request, submitted))
                    .await
            };
            match result {
                Ok(result) => json!({"type":"reply","correlation_id":id,"result":result}),
                Err(error) => failure(id, error),
            }
        })
    }
}
fn failure(id: Value, error: Error) -> Value {
    let code = match &error {
        Error::Conflict(_) => "conflict",
        Error::Invalid => "invalid_argument",
        Error::Unauthenticated => "unauthenticated",
        Error::DeadlineExceeded => "deadline_exceeded",
        Error::Unavailable => "unavailable",
        Error::UnsupportedVersion => "unsupported_version",
        Error::Full => "resource_exhausted",
        Error::Denied => "permission_denied",
        Error::Authority(e) => match e {
            AuthorityError::Unauthenticated => "unauthenticated",
            AuthorityError::PermissionDenied => "permission_denied",
            AuthorityError::ResourceExhausted => "resource_exhausted",
            AuthorityError::InvalidArgument => "invalid_argument",
            AuthorityError::Storage => "unavailable",
        },
        _ => "unavailable",
    };
    let details = if let Error::Conflict(expected) = error {
        json!({"expected_offset":expected})
    } else {
        json!({})
    };
    json!({"type":"error","correlation_id":id,"error":{"code":code,"message":code,"retryable":matches!(code,"unavailable"|"resource_exhausted"),"details":details}})
}
