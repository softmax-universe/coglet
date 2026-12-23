//! Explicit upper-layer hosted composition. No new wire or guest authority.
use crate::{
    Error, Store,
    memory_boundary::Witness,
    work_router::{
        MsgKind, WorkClock, WorkRole,
        drive::{LiveDriver, LiveLimits},
    },
};
use coglet_proto::peering::PeeringSession;
use coglet_runtime::{RuntimeClockSource, RuntimeService, SurfaceBinding, SurfaceSession};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub use crate::work_router::work_admission::ask::AskPolicy;

type RuntimeRef = Arc<Mutex<RuntimeService>>;
fn unix() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|v| v.as_secs())
}
fn refused(_: impl std::fmt::Display) -> Error {
    Error::Denied
}

// Never format arbitrary native/transport errors: they may contain private data.
// Exact matches only, so added context or provider text cannot escape this list.
fn calibration_failure(error: &str) -> &'static str {
    match error {
        "Work calibration executor clock before unavailable" => "executor_clock_before",
        "Work calibration executor clock after unavailable" => "executor_clock_after",
        "Work calibration executor mismatch" => "executor_mismatch",
        "Work calibration binding invalid" => "binding_invalid",
        "Work calibration peer observation unavailable" => "peer_observation",
        "Work calibration source retired or rolled back" => "source_retired",
        "Work calibration overflow" => "overflow",
        "Work calibration expired or unavailable" => "deadline_unavailable",
        "missing Work request"
        | "missing Work origin"
        | "missing Work owner"
        | "missing Work epoch"
        | "missing Work deadline"
        | "missing original correlation" => "invalid_original",
        _ => "unavailable",
    }
}

#[cfg(test)]
#[test]
fn calibration_failure_labels_are_closed_and_never_include_error_text() {
    for (error, label) in [
        (
            "Work calibration executor clock before unavailable",
            "executor_clock_before",
        ),
        (
            "Work calibration executor clock after unavailable",
            "executor_clock_after",
        ),
        ("Work calibration executor mismatch", "executor_mismatch"),
        ("Work calibration binding invalid", "binding_invalid"),
        (
            "Work calibration peer observation unavailable",
            "peer_observation",
        ),
        (
            "Work calibration source retired or rolled back",
            "source_retired",
        ),
        ("Work calibration overflow", "overflow"),
        (
            "Work calibration expired or unavailable",
            "deadline_unavailable",
        ),
        ("missing Work request", "invalid_original"),
        ("private provider response", "unavailable"),
        (
            "Work calibration peer observation unavailable: private response",
            "unavailable",
        ),
    ] {
        assert_eq!(calibration_failure(error), label);
    }
}

struct CancelOnDrop(Arc<AtomicBool>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}
/// One receiver and one original peer lifetime. Reconnection cannot adopt an
/// attempted ID, nor can dropping this worker renew its native clock evidence.
pub struct Executor {
    runtime: RuntimeRef,
    pub clock: RuntimeClockSource,
    witness: Witness,
    source: String,
    used: AtomicBool,
    ask: Option<Arc<AskPolicy>>,
    peer: Option<iroh::EndpointId>,
    additional: Vec<Executor>,
    gate: Arc<tokio::sync::Mutex<()>>,
}
impl Executor {
    pub fn new(runtime: RuntimeRef, witness: Witness, source: String) -> crate::Result<Self> {
        SurfaceBinding::new(source.clone(), vec![witness.target.clone()]).map_err(refused)?;
        let clock = RuntimeClockSource::bind(runtime.clone()).map_err(refused)?;
        Ok(Self::with_clock(runtime, witness, source, clock))
    }
    fn with_clock(
        runtime: RuntimeRef,
        witness: Witness,
        source: String,
        clock: RuntimeClockSource,
    ) -> Self {
        Self {
            runtime,
            clock,
            witness,
            source,
            used: AtomicBool::new(false),
            ask: None,
            peer: None,
            additional: Vec::new(),
            gate: Arc::new(tokio::sync::Mutex::new(())),
        }
    }
    pub(crate) fn target(&self) -> &str {
        &self.witness.target
    }
    pub(crate) fn dispatcher(mut all: Vec<Self>) -> crate::Result<Self> {
        if all.is_empty() {
            return Err(Error::Invalid);
        }
        let mut primary = all.remove(0);
        primary.additional = all;
        Ok(primary)
    }
    pub fn with_ask_policy(mut self, policy: Arc<AskPolicy>) -> Self {
        self.ask = Some(policy);
        self
    }
    pub(crate) fn accepts_peer(&self, peer: iroh::EndpointId) -> bool {
        self.peer.is_none_or(|original| original == peer)
    }
    pub(crate) fn for_peer(&self, peer: iroh::EndpointId) -> Option<&Self> {
        std::iter::once(self)
            .chain(self.additional.iter())
            .find(|e| e.accepts_peer(peer))
    }
    pub(crate) fn append_target(
        all: &mut Vec<Self>,
        runtime: RuntimeRef,
        clock: RuntimeClockSource,
        source: &str,
        witnesses: Vec<(iroh::EndpointId, Witness)>,
        ask: Option<Arc<AskPolicy>>,
    ) {
        let gate = Arc::new(tokio::sync::Mutex::new(()));
        for (peer, witness) in witnesses {
            let mut executor =
                Self::with_clock(runtime.clone(), witness, source.into(), clock.clone());
            executor.peer = Some(peer);
            executor.gate = gate.clone();
            executor.ask = ask.clone();
            all.push(executor);
        }
    }
    fn session(&self, now: u64) -> crate::Result<SurfaceSession> {
        let mut s = SurfaceSession::with_service(
            SurfaceBinding::new(self.source.clone(), vec![self.witness.target.clone()])
                .map_err(refused)?,
            self.runtime.clone(),
        )
        .map_err(refused)?;
        let epoch = s.grant_epoch().checked_add(1).ok_or(Error::Full)?;
        send(
            &mut s,
            now,
            json!({"type":"hello","body":{"surface":self.source,"offer":{"versions":["0.2","0.1"]},"clock":now,"correlation_id":"a".repeat(32)}}),
        )?;
        let catalog: Value = serde_json::from_slice(include_bytes!(
            "../../../spec/catalogs/intent.catalog.v1.json"
        ))?;
        let mut entries = Vec::new();
        for (name, resources) in catalog["entries"].as_object().ok_or(Error::Invalid)? {
            let mut entry = json!({"name":name,"events":[],"reads":[],"actions":[],"exclusive":resources,"schemas":{}});
            for (op, spec) in catalog["operations"].as_object().ok_or(Error::Invalid)? {
                if spec["entry"] != *name {
                    continue;
                }
                let direction = if spec["direction"] == "event" {
                    "events"
                } else {
                    "actions"
                };
                entry[direction]
                    .as_array_mut()
                    .ok_or(Error::Invalid)?
                    .push(json!(op));
                entry["schemas"][op] = spec["input"].clone();
            }
            entries.push(entry);
        }
        send(
            &mut s,
            now,
            json!({"type":"capabilities","body":{"revision":1,"clock":now,"entries":entries,"correlation_id":"b".repeat(32)}}),
        )?;
        send(
            &mut s,
            now,
            json!({"type":"grants","body":{"epoch":epoch,"entries":[{"coglet":self.witness.target,"operations":["intent.assign","intent.complete"],"resources":[],"expires":now.checked_add(30_000_000).ok_or(Error::Invalid)?}],"correlation_id":"c".repeat(32)}}),
        )?;
        Ok(s)
    }
    pub async fn run(&self, store: Arc<Mutex<Store>>, peer: PeeringSession) -> crate::Result<()> {
        self.run_until_stopped(store, peer, Arc::new(AtomicBool::new(false)))
            .await
    }
    pub(crate) async fn run_until_stopped(
        &self,
        store: Arc<Mutex<Store>>,
        peer: PeeringSession,
        stopped: Arc<AtomicBool>,
    ) -> crate::Result<()> {
        if !self.claim() {
            return Err(Error::Denied);
        }
        self.run_claimed_until_stopped(store, peer, stopped).await
    }
    pub(crate) fn claim(&self) -> bool {
        !self.used.swap(true, Ordering::AcqRel)
    }
    pub(crate) fn is_claimed(&self) -> bool {
        self.used.load(Ordering::Acquire)
    }
    pub(crate) async fn run_claimed_until_stopped(
        &self,
        store: Arc<Mutex<Store>>,
        peer: PeeringSession,
        stopped: Arc<AtomicBool>,
    ) -> crate::Result<()> {
        let mut skipped = BTreeSet::new();
        loop {
            if stopped.load(Ordering::Acquire) {
                return Err(Error::Denied);
            }
            if !peer.is_mutually_enrolled() {
                tokio::time::sleep(Duration::from_millis(10)).await;
                continue;
            }
            let candidate = store
                .lock()
                .map_err(|_| Error::Unavailable)?
                .work_executor_next_delivery_for_peer(
                    &self.witness.target,
                    &skipped,
                    self.peer.as_ref().map(|p| format!("hub:{p}")).as_deref(),
                )
                .map_err(|error| {
                    eprintln!("installed Work candidate refused");
                    error
                })?;
            let Some(id) = candidate else {
                tokio::time::sleep(Duration::from_millis(20)).await;
                continue;
            };
            let Ok(_gate) = self.gate.try_lock() else {
                tokio::time::sleep(Duration::from_millis(20)).await;
                continue;
            };
            // No Store/coordinator lock crosses the authenticated clock exchange.
            let original = store
                .lock()
                .map_err(|_| Error::Unavailable)?
                .work_executor_original(&self.witness, &id)
                .map_err(|error| {
                    eprintln!("installed Work original admission refused");
                    error
                })?;
            // Do not burn an ask while its provider/continuation join is closed.
            // Enable only with the same-Store per-poll provider owner, not by
            // removing the runtime's independent unsupported-output guards.
            if original["args"]["kind"] == "ask" && self.ask.is_none() {
                return Err(Error::Denied);
            }
            let correlation = hex::encode(iroh::SecretKey::generate().to_bytes());
            let evidence = self
                .clock
                .calibrate_work_request(&peer, &correlation[..32], &original)
                .await
                .map_err(|error| {
                    eprintln!(
                        "installed Work calibration refused: {}",
                        calibration_failure(&error)
                    );
                    refused(error)
                })?;
            let now = self
                .clock
                .observe_when_ready()
                .await
                .map_err(refused)?
                .logical_us();
            let mut session = self.session(now).map_err(|error| {
                eprintln!("installed Work source session refused");
                error
            })?;
            let seq = self
                .runtime
                .lock()
                .map_err(|_| Error::Unavailable)?
                .next_work_source_sequence(&self.source)
                .map_err(refused)?;
            let event = json!({"source":self.source,"kind":"intent.assign","seq":seq,"logical_time":self.clock.observe_when_ready().await.map_err(refused)?.logical_us(),"correlation_id":evidence.correlation(),"payload":evidence.request_body()});
            tokio::time::timeout(Duration::from_secs(1), async {
                loop {
                    let admitted = store
                        .lock()
                        .map_err(|_| Error::Unavailable)?
                        .work_executor_try_admit(
                            &self.witness,
                            &self.runtime,
                            &session,
                            &peer,
                            &event,
                            evidence.clone(),
                        )
                        .map_err(|error| {
                            eprintln!("installed Work native admission refused");
                            error
                        })?;
                    if admitted {
                        return Ok::<_, Error>(());
                    }
                    // Only a known pre-entry busy result can retry. The original
                    // evidence/deadline is unchanged; no calibration renewal.
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .map_err(|_| Error::Unavailable)??;
            // Once admitted, every failure is possibly entered. Never select it again.
            skipped.insert(id.clone());
            let runtime = self.runtime.clone();
            let now = self
                .clock
                .observe_when_ready()
                .await
                .map_err(refused)?
                .logical_us();
            session = tokio::task::spawn_blocking(move || {
                session.pump_dispatch(now).map_err(|error| {
                    eprintln!("installed Work native dispatch refused");
                    refused(error)
                })?;
                Ok::<_, Error>(session)
            })
            .await
            .map_err(|_| Error::Unavailable)??;
            if original["args"]["kind"] == "ask"
                && runtime
                    .lock()
                    .map_err(|_| Error::Unavailable)?
                    .calibrated_work_completion(&id)
                    .is_err()
            {
                let policy = self.ask.clone().ok_or(Error::Denied)?;
                let shared = store.clone();
                let receiver = runtime.clone();
                let peer = peer.clone();
                let request = id.clone();
                let witness = Witness {
                    hub: self.witness.hub,
                    device: self.witness.device,
                    target: self.witness.target.clone(),
                    scope: self.witness.scope.clone(),
                    grant: self.witness.grant.clone(),
                    delegation_generation: self.witness.delegation_generation,
                };
                let cancelled = Arc::new(AtomicBool::new(false));
                let stop = cancelled.clone();
                let _cancel_on_drop = CancelOnDrop(cancelled.clone());
                let mut worker = tokio::task::spawn_blocking(move || {
                    let mut secrets = |name: &str| {
                        std::env::var(name)
                            .map_err(|_| "injected Work secret unavailable".to_owned())
                    };
                    crate::work_router::work_admission::ask::run(
                        &shared,
                        &receiver,
                        &witness,
                        &peer,
                        &request,
                        &policy,
                        &mut secrets,
                        &stop,
                    )
                });
                let outcome = loop {
                    tokio::select! {
                        result = &mut worker => break result.map_err(|_| Error::Unavailable)?,
                        _ = tokio::time::sleep(Duration::from_millis(200)) => {
                            let failed = match self.clock.observe_when_ready().await {
                                Ok(now) => send(&mut session,now.logical_us(),json!({"type":"health","body":{"state":"ready","clock":now.logical_us(),"pending":0,"correlation_id":"d".repeat(32)}})).is_err(),
                                Err(_) => true,
                            };
                            if failed || stopped.load(Ordering::Acquire) {
                                cancelled.store(true,Ordering::Release);
                            }
                        }
                    }
                };
                // Join the provider before any expiry cleanup: no late provider
                // poll or reply may race the timer-only native retirement.
                let cleanup = if outcome.is_err() {
                    loop {
                        if stopped.load(Ordering::Acquire) {
                            return Err(Error::Denied);
                        }
                        if runtime
                            .lock()
                            .map_err(|_| Error::Unavailable)?
                            .calibrated_work_cleanup_pending(&id)
                            .map_err(refused)?
                        {
                            break true;
                        }
                        let now = self
                            .clock
                            .observe_when_ready()
                            .await
                            .map_err(refused)?
                            .logical_us();
                        send(
                            &mut session,
                            now,
                            json!({"type":"health","body":{"state":"ready","clock":now,"pending":0,"correlation_id":"d".repeat(32)}}),
                        )?;
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                } else {
                    false
                };
                let now = self
                    .clock
                    .observe_when_ready()
                    .await
                    .map_err(refused)?
                    .logical_us();
                session = tokio::task::spawn_blocking(move || {
                    session.pump_dispatch(now).map_err(|error| {
                        eprintln!("installed Work native dispatch refused");
                        refused(error)
                    })?;
                    Ok::<_, Error>(session)
                })
                .await
                .map_err(|_| Error::Unavailable)??;
                if cleanup {
                    if !runtime
                        .lock()
                        .map_err(|_| Error::Unavailable)?
                        .calibrated_work_cleanup_complete(&id)
                    {
                        return Err(Error::Unavailable);
                    }
                    // Expiry is not completion. Keep the attempted Store row and
                    // original admission fenced; never create or dispatch report.
                    drop(session);
                    continue;
                }
            }
            tokio::time::timeout(Duration::from_secs(1), async {
                loop {
                    if store
                        .lock()
                        .map_err(|_| Error::Unavailable)?
                        .work_executor_try_complete_calibrated(&self.witness, &runtime, &id)?
                        .is_some()
                    {
                        return Ok::<_, Error>(());
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .map_err(|_| {
                eprintln!("installed Work completion coordinator timed out");
                Error::Unavailable
            })?
            .map_err(|error| {
                eprintln!("installed Work calibrated completion refused");
                error
            })?;
            let source = self.clock.clone();
            let driver = LiveDriver::new(
                Arc::new(move || WorkClock {
                    unix_s: unix(),
                    logical_us: source.observe().ok().map(|s| s.logical_us()),
                }),
                None,
                LiveLimits::default(),
            )?
            .for_calibrated_receiver(self.runtime.clone());
            let retry_until = tokio::time::Instant::now() + Duration::from_secs(1);
            loop {
                // Bound only pre-entry retries, never drop an in-flight dispatch:
                // its child must join before this source session can be released.
                match driver
                    .dispatch(&store, &peer, WorkRole::Executor, &id, MsgKind::Report)
                    .await
                {
                    Ok(state) if state.as_deref() == Some("accepted") => break,
                    Err(Error::WorkReceiverBusy) if tokio::time::Instant::now() < retry_until => {
                        // Only this once-only owner drives this report. A joined
                        // child must have returned, and no durable attempt may
                        // exist, before retrying a pre-poll busy refusal.
                        let attempted: bool = store.lock().map_err(|_| Error::Unavailable)?.db
                                .query_row("SELECT EXISTS(SELECT 1 FROM work_router_msgs WHERE role='executor' AND request=?1 AND kind='report' AND attempts>0)", [&id], |r| r.get(0))?;
                        if attempted {
                            return Err(Error::Unavailable);
                        }
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    Err(error) => return Err(error),
                    _ => return Err(Error::Unavailable),
                }
            }
            // Keep the exact source Session alive until the last report poll returns.
            drop(session);
        }
    }
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    root: std::path::PathBuf,
    identity_path: std::path::PathBuf,
    listen: std::net::SocketAddr,
    target: String,
    source: String,
    peering: crate::peering_service::Settings,
    #[serde(default)]
    ask: Option<AskPolicy>,
    /// Additive owner-bound runtimes on the existing listener. The legacy
    /// target remains primary so its original-peer lifetime is unchanged.
    #[serde(default)]
    additional_targets: Vec<TargetSettings>,
    #[cfg(feature = "private-ownership-foundation")]
    #[serde(default)]
    conversation: Option<conversation::Config>,
}
#[derive(Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TargetSettings {
    target: String,
    source: String,
    #[serde(default)]
    ask: Option<AskPolicy>,
}
impl Settings {
    fn targets(&self) -> Result<Vec<TargetSettings>, String> {
        let mut targets = vec![TargetSettings {
            target: self.target.clone(),
            source: self.source.clone(),
            ask: self.ask.clone(),
        }];
        targets.extend(self.additional_targets.clone());
        if targets.len() > 64 {
            return Err("too many Work targets".into());
        }
        let mut seen = BTreeSet::new();
        for binding in &targets {
            SurfaceBinding::new(binding.source.clone(), vec![binding.target.clone()])
                .map_err(|_| "Work source invalid")?;
            if !seen.insert(binding.target.clone()) {
                return Err("Work target duplicated".into());
            }
        }
        Ok(targets)
    }
}
struct PreparedTarget {
    settings: TargetSettings,
    witnesses: Vec<(iroh::EndpointId, Witness)>,
}
struct Prepared {
    settings: Settings,
    store: Arc<Mutex<Store>>,
    targets: Vec<PreparedTarget>,
}
#[derive(Default)]
pub struct Host {
    prepared: Mutex<Option<Prepared>>,
    #[cfg(feature = "private-ownership-foundation")]
    receivers: Mutex<Option<local_receivers::Inputs>>,
}
#[cfg(feature = "private-ownership-foundation")]
mod conversation;
#[cfg(feature = "private-ownership-foundation")]
mod local_receivers;
#[cfg(test)]
pub(crate) mod tests;
impl coglet_runtime::router_service::Composition for Host {
    #[cfg(feature = "private-ownership-foundation")]
    fn local_collaborator_factory(
        &self,
    ) -> Result<Option<Arc<dyn coglet_runtime::router_service::LocalCollaboratorFactory>>, String>
    {
        self.prepare_local_receivers()
    }
    fn entry_authorities(
        &self,
        value: &Value,
    ) -> Result<
        std::collections::BTreeMap<String, Arc<dyn coglet_runtime::RuntimeEntryAuthority>>,
        String,
    > {
        let settings: Settings = serde_json::from_value(value.clone())
            .map_err(|_| "invalid installed Work configuration")?;
        if !settings.identity_path.is_absolute()
            || settings.listen.port() == 0
            || !settings.root.is_absolute()
            || !settings.root.join("kernel.db").is_file()
            || settings.peering.work_clock.is_some()
            || settings.peering.links.is_empty()
            || settings.peering.links.len() > 64
        {
            return Err("installed Work requires an existing sole Store and pinned peers".into());
        }
        // Serialize startup and refuse repeated owners before any policy writes.
        let mut slot = self.prepared.lock().map_err(|_| "Work owner poisoned")?;
        if slot.is_some() {
            return Err("Work owner already configured".into());
        }
        let store =
            Store::open(settings.root.join("kernel.db")).map_err(|_| "Work Store unavailable")?;
        let bindings = settings.targets()?;
        #[cfg(feature = "private-ownership-foundation")]
        if let Some(conversation) = &settings.conversation {
            conversation.check(&bindings)?;
        }
        let store = Arc::new(Mutex::new(store));
        let mut providers = std::collections::BTreeMap::new();
        let mut targets = Vec::new();
        let mut peers = BTreeSet::new();
        for binding in bindings {
            let guard = store.lock().map_err(|_| "Work owner poisoned")?;
            let mut witnesses = Vec::new();
            let bodies = guard.db.prepare(
                "SELECT body FROM work_router_links WHERE role='executor' AND active=1 AND executor=?1 ORDER BY link"
            ).map_err(|_| "Work links unavailable")?.query_map([&binding.target], |r| r.get::<_, String>(0))
                .map_err(|_| "Work links unavailable")?.collect::<Result<Vec<_>, _>>()
                .map_err(|_| "Work links unavailable")?;
            for configured in &settings.peering.links {
                for body in &bodies {
                    let link: crate::work_router::WorkLink =
                        serde_json::from_str(&body).map_err(|_| "Work link invalid")?;
                    if link.private.is_some() {
                        continue;
                    }
                    if configured.household != link.household
                        || configured.local_router != link.local_router
                        || configured.remote_router != link.remote_router
                    {
                        continue;
                    }
                    let witness = guard
                        .work_router_pinned_witness_for(
                            WorkRole::Executor,
                            &binding.target,
                            (&link.origin, &link.local_router, &link.remote_router),
                        )
                        .map_err(|_| "Work witness unavailable")?;
                    let peer = link
                        .remote_router
                        .strip_prefix("hub:")
                        .ok_or("Work peer invalid")?
                        .parse()
                        .map_err(|_| "Work peer invalid")?;
                    if !peers.insert(peer) {
                        return Err("Work peer ambiguous".into());
                    }
                    witnesses.push((peer, witness));
                }
            }
            let (_, witness) = witnesses.first().ok_or("Work witness unavailable")?;
            drop(guard);
            let provider = crate::runtime_entry::StoreEntryAuthority::new(
                store.clone(),
                Witness {
                    hub: witness.hub,
                    device: witness.device,
                    target: witness.target.clone(),
                    scope: witness.scope.clone(),
                    grant: witness.grant.clone(),
                    delegation_generation: witness.delegation_generation,
                },
                Arc::new(unix),
            );
            let provider =
                provider.with_work_witnesses(witnesses.iter().map(|(_, w)| w.clone()).collect());
            let provider = if let Some(policy) = &binding.ask {
                provider.with_ask_policy(Arc::new(policy.clone()))
            } else {
                provider
            };
            let provider: Arc<dyn coglet_runtime::RuntimeEntryAuthority> = Arc::new(provider);
            providers.insert(binding.target.clone(), provider);
            targets.push(PreparedTarget {
                settings: binding,
                witnesses,
            });
        }
        let policies = targets
            .iter()
            .filter_map(|target| {
                target
                    .settings
                    .ask
                    .as_ref()
                    .map(|p| (target.settings.target.as_str(), p))
            })
            .collect::<Vec<_>>();
        if !policies.is_empty() {
            store
                .lock()
                .map_err(|_| "Work owner poisoned")?
                .work_ask_provision_all(&policies)
                .map_err(|_| "Work ask policy refused")?;
        }
        *slot = Some(Prepared {
            settings,
            store,
            targets,
        });
        Ok(providers)
    }
    fn run(
        &self,
        handler: coglet_runtime::DeviceHandler,
        mut stop: tokio::sync::oneshot::Receiver<()>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + '_>> {
        Box::pin(async move {
            let Prepared {
                settings,
                store,
                targets,
            } = self
                .prepared
                .lock()
                .map_err(|_| "Work owner poisoned")?
                .take()
                .ok_or("Work owner not configured")?;
            let mut all = Vec::new();
            for PreparedTarget {
                settings: binding,
                witnesses,
            } in targets
            {
                let runtime = handler
                    .share_service(&binding.target)
                    .ok_or("Work installed receiver unavailable")?;
                // Bind each receiver's own retained clock, never the primary's.
                let clock = tokio::time::timeout(Duration::from_secs(1), async {
                    loop {
                        match RuntimeClockSource::bind(runtime.clone()) {
                            Ok(clock) => break Ok(clock),
                            Err(error) if error == "runtime clock source busy" => {
                                tokio::time::sleep(Duration::from_millis(5)).await
                            }
                            Err(_) => break Err("Work receiver unavailable"),
                        }
                    }
                })
                .await
                .map_err(|_| "Work receiver busy")??;
                Executor::append_target(
                    &mut all,
                    runtime,
                    clock,
                    &binding.source,
                    witnesses,
                    binding.ask.map(Arc::new),
                );
            }
            let executor = Executor::dispatcher(all).map_err(|_| "Work targets unavailable")?;
            let peer = executor.peer.ok_or("Work peer unavailable")?;
            let executor = Arc::new(executor);
            use std::os::unix::fs::PermissionsExt;
            let meta = std::fs::symlink_metadata(&settings.identity_path)
                .map_err(|_| "Work identity unavailable")?;
            if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
                return Err("Work identity must be private".into());
            }
            let raw =
                std::fs::read(settings.identity_path).map_err(|_| "Work identity unavailable")?;
            let bytes = if raw.len() == 32 {
                raw
            } else {
                hex::decode(
                    std::str::from_utf8(&raw)
                        .map_err(|_| "Work identity invalid")?
                        .trim(),
                )
                .map_err(|_| "Work identity invalid")?
            };
            let key = iroh::SecretKey::from_bytes(
                &bytes.try_into().map_err(|_| "Work identity invalid")?,
            );
            let remotes: BTreeSet<iroh::EndpointId> = settings
                .peering
                .links
                .iter()
                .map(|p| {
                    p.remote_router
                        .strip_prefix("hub:")
                        .ok_or("Work peer invalid")?
                        .parse()
                        .map_err(|_| "Work peer invalid")
                })
                .collect::<Result<_, _>>()?;
            #[cfg(feature = "private-ownership-foundation")]
            let conversation = match settings.conversation {
                Some(config) => Some(
                    conversation::Server::start(config, handler.clone(), store.clone(), &remotes)
                        .await?,
                ),
                None => None,
            };
            let should_dial = settings.peering.drive.is_some();
            let service = Arc::new(
                crate::peering_service::Service::from_store(store, key.public(), settings.peering)
                    .map_err(|_| "Work peering refused")?
                    .with_executor(executor),
            );
            let endpoint = iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
                .secret_key(key)
                .alpns(vec![coglet_proto::peering::PEERING_ALPN.to_vec()])
                .bind_addr(settings.listen)
                .map_err(|_| "Work bind refused")?
                .bind()
                .await
                .map_err(|_| "Work bind unavailable")?;
            println!(
                "{}",
                json!({"installed_work":"listening","local":endpoint.id().to_string(),"target":settings.target})
            );
            {
                let mut tasks = tokio::task::JoinSet::new();
                let dial = async {
                    if should_dial {
                        service.clone().dial_work(endpoint.clone(), peer).await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                };
                tokio::pin!(dial);
                let mut dial_ended = false;
                let primary = peer;
                let mut stopped = false;
                let reason = loop {
                    tokio::select! {
                        _ = &mut stop => {
                            stopped = true;
                            break "Work host stopped";
                        },
                        _ = &mut dial => {
                            dial_ended = true;
                            break "Work configured peer ended";
                        },
                        incoming = endpoint.accept() => {
                            let Some(incoming) = incoming else { break "Work listener ended"; };
                            if tasks.len() >= 8 { drop(incoming); continue; }
                            let service = service.clone();
                            let remotes = remotes.clone();
                            tasks.spawn(async move {
                                if let Ok(Ok(connection)) = tokio::time::timeout(Duration::from_secs(10), incoming).await {
                                    if remotes.contains(&connection.remote_id()) {
                                        let peer = connection.remote_id();
                                        return service.serve_work(connection).await.then_some(peer);
                                    }
                                    connection.close(1u32.into(), b"unprovisioned peer");
                                }
                                None
                            });
                        },
                        Some(result) = tasks.join_next(), if !tasks.is_empty() => {
                            if let Ok(Some(peer)) = result {
                                if peer == primary { break "Work original peer ended"; }
                                eprintln!("installed Work peer ended; remaining peers retained");
                            }
                        },
                    }
                };
                // Close wakes Service::serve_work, which signals cancellation
                // and awaits execution, including the actual spawn_blocking ask.
                endpoint.close().await;
                if should_dial && !dial_ended {
                    dial.await;
                }
                while tasks.join_next().await.is_some() {}
                #[cfg(feature = "private-ownership-foundation")]
                if let Some(conversation) = conversation {
                    // Conversation does not depend on any Work peer. It serves
                    // until the host is stopped.
                    if !stopped {
                        eprintln!("installed Work ended: {reason}; conversation retained");
                        let _ = (&mut stop).await;
                    }
                    conversation.shutdown().await;
                }
                // Without the feature nothing reads it.
                let _ = stopped;
                Err(reason.into())
            }
        })
    }
}
fn send(s: &mut SurfaceSession, now: u64, message: Value) -> crate::Result<()> {
    if s.send(&coglet_runtime::cbor(&message).map_err(refused)?, now) != 0 {
        return Err(Error::Denied);
    }
    while let Some(frame) = s.pop() {
        let reply: Value = coglet_proto::wire::decode(&frame).map_err(refused)?;
        if reply["type"] == "error" {
            return Err(Error::Denied);
        }
    }
    Ok(())
}
