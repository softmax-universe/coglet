//! Opt-in nonprivate daemon peering. No executor or private transport.
mod drive;
mod work_clock;
use crate::{
    Error, Store,
    peering::{PeerLinkPin, PeeringLimits, PeeringRouter},
    work_router::Ingested,
};
use coglet_proto::peering::{PeeringContext, PeeringHandler, PeeringSession, peer_failure};
use iroh::{EndpointId, endpoint::Connection};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    future::Future,
    path::Path,
    pin::Pin,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Exact transport pins only; never installs Authority or capability grants.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub links: Vec<Link>,
    #[serde(default)]
    pub drive: Option<drive::Settings>,
    #[serde(default)]
    pub work_clock: Option<work_clock::Settings>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub household: String,
    pub local_router: String,
    pub remote_router: String,
    pub attending: String,
}
#[derive(Clone)]
pub struct Service {
    local: EndpointId,
    links: Arc<BTreeMap<EndpointId, PeerLinkPin>>,
    router: PeeringRouter,
    operations: Arc<tokio::sync::Semaphore>,
    driver: Option<Arc<drive::Driver>>,
    work_clock: Option<Arc<work_clock::Source>>,
    #[cfg(feature = "installed-work-host")]
    executor: Option<Arc<crate::installed_work::Executor>>,
}
impl Service {
    pub fn open(root: &Path, local: EndpointId, settings: Settings) -> crate::Result<Self> {
        Self::from_store(
            Arc::new(Mutex::new(Store::open(root.join("kernel.db"))?)),
            local,
            settings,
        )
    }
    pub fn from_store(
        shared: Arc<Mutex<Store>>,
        local: EndpointId,
        settings: Settings,
    ) -> crate::Result<Self> {
        if settings.links.is_empty() || settings.links.len() > 64 {
            return Err(Error::Invalid);
        }
        let mut store = shared.lock().map_err(|_| Error::Unavailable)?;
        let mut links = BTreeMap::new();
        for link in settings.links {
            let remote: EndpointId = link
                .remote_router
                .strip_prefix("hub:")
                .ok_or(Error::Invalid)?
                .parse()
                .map_err(|_| Error::Invalid)?;
            if link.local_router != format!("hub:{local}") || remote == local {
                return Err(Error::Invalid);
            }
            let pin = PeerLinkPin {
                household: link.household,
                local_router: link.local_router,
                remote_router: link.remote_router,
                attending: link.attending,
            };
            // Validate against durable operator pins; configuration cannot reactivate revoked pins.
            store.peering_verify_enroll(
                &pin.remote_router,
                &pin.local_router,
                &enrollment(&pin, false),
            )?;
            if links.insert(remote, pin).is_some() {
                return Err(Error::Invalid);
            }
        }
        // Receiver-local logical clock, NEVER Unix time. Senders must already
        // possess this process epoch's explicit clock mapping; ingress does not
        // discover a runtime map or authorize replay across receiver restart.
        let driver = settings
            .drive
            .map(|s| drive::Driver::open(&mut store, s, &links).map(Arc::new))
            .transpose()?;
        let work_clock = settings
            .work_clock
            .map(work_clock::Source::open)
            .transpose()?
            .map(Arc::new);
        let started = Instant::now();
        let clock = driver
            .as_ref()
            .map(|d| d.clock.clone())
            .unwrap_or_else(|| Arc::new(move || u64::try_from(started.elapsed().as_micros()).ok()));
        drop(store);
        let router = PeeringRouter::new(
            local,
            shared,
            clock,
            Arc::new(|| true),
            PeeringLimits::default(),
        );
        Ok(Self {
            local,
            links: Arc::new(links),
            router,
            operations: Arc::new(tokio::sync::Semaphore::new(32)),
            driver,
            work_clock,
            #[cfg(feature = "installed-work-host")]
            executor: None,
        })
    }
    #[cfg(feature = "installed-work-host")]
    pub fn with_executor(mut self, executor: Arc<crate::installed_work::Executor>) -> Self {
        let source = executor.clock.clone();
        self.router = PeeringRouter::new(
            self.local,
            self.router.store().clone(),
            Arc::new(move || source.observe().ok().map(|s| s.logical_us())),
            Arc::new(|| true),
            PeeringLimits::default(),
        );
        self.executor = Some(executor);
        self
    }
    /// Connect to finitely configured exact peers once. Failure consumes this
    /// attempt; there is no inferred runtime epoch or automatic reconnect.
    pub async fn dial(self: Arc<Self>, endpoint: iroh::Endpoint) {
        self.dial_sessions(endpoint, None).await;
    }
    /// Installed Work lifetime follows only its original, never an auxiliary
    /// peer. An inbound-only original is supervised by the accept loop.
    #[cfg(feature = "installed-work-host")]
    pub(crate) async fn dial_work(self: Arc<Self>, endpoint: iroh::Endpoint, original: EndpointId) {
        self.dial_sessions(endpoint, Some(original)).await;
    }
    async fn dial_sessions(
        self: Arc<Self>,
        endpoint: iroh::Endpoint,
        original: Option<EndpointId>,
    ) {
        let mut tasks = tokio::task::JoinSet::new();
        if let Some(driver) = &self.driver {
            for address in driver.dial.clone() {
                let remote = address.id;
                let (service, endpoint) = (self.clone(), endpoint.clone());
                tasks.spawn(async move {
                    if let Ok(Ok(connection)) = tokio::time::timeout(
                        Duration::from_secs(10),
                        endpoint.connect(address, coglet_proto::peering::PEERING_ALPN),
                    )
                    .await
                        && service.clone().serve_work(connection).await
                    {
                        return Some(remote);
                    }
                    // A redundant outbound failure cannot end a live inbound original.
                    #[cfg(feature = "installed-work-host")]
                    if service
                        .executor
                        .as_ref()
                        .and_then(|e| e.for_peer(remote))
                        .is_some_and(|e| e.is_claimed())
                    {
                        return None;
                    }
                    Some(remote)
                });
            }
        }
        while let Some(result) = tasks.join_next().await {
            // A panic cannot be attributed safely; fail closed.
            if original.is_some() && (result.is_err() || result.ok().flatten() == original) {
                // Wake serving and let it JOIN execution, rather than aborting it.
                endpoint.close().await;
                while tasks.join_next().await.is_some() {}
                return;
            }
        }
        if original.is_some() {
            // Inbound-only and redundant outbound attempts must keep the host
            // alive, but endpoint shutdown must release this lifetime sentinel.
            endpoint.closed().await;
        }
    }
    pub async fn serve(self: Arc<Self>, connection: Connection) {
        self.serve_work(connection).await;
    }
    /// True only for the admitted installed original, not a matching duplicate.
    pub(crate) async fn serve_work(self: Arc<Self>, connection: Connection) -> bool {
        let Some(pin) = self.links.get(&connection.remote_id()).cloned() else {
            connection.close(1u32.into(), b"unprovisioned peer");
            return false;
        };
        let driver = match self
            .driver
            .as_ref()
            .map(|d| d.acquire(connection.remote_id()))
            .transpose()
        {
            Ok(driver) => driver.flatten(),
            Err(_) => {
                connection.close(1u32.into(), b"clock mapping consumed");
                return false;
            }
        };
        let Ok(session) = PeeringSession::new(connection.clone(), self.local) else {
            return false;
        };
        let serving = session.clone().serve(self.clone());
        let enroll = async {
            let result = tokio::time::timeout(
                Duration::from_secs(10),
                session.enroll(self.enrollment_offer(&pin)),
            )
            .await;
            if !matches!(result, Ok(Ok(ref reply)) if reply["method"] == "peer.enrolled") {
                session.revoke();
                connection.close(1u32.into(), b"enrollment refused");
            }
        };
        let serving = async {
            let _ = tokio::join!(serving, enroll);
        };
        #[cfg(feature = "installed-work-host")]
        if let Some(executor) = self
            .executor
            .as_ref()
            .and_then(|e| e.for_peer(connection.remote_id()))
        {
            if !executor.claim() {
                session.revoke();
                connection.close(1u32.into(), b"installed Work already admitted");
                return false;
            }
            let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let execution = executor.run_claimed_until_stopped(
                self.router.store().clone(),
                session.clone(),
                stopped.clone(),
            );
            tokio::pin!(execution);
            let result = tokio::select! {
                _ = serving => {
                    stopped.store(true, std::sync::atomic::Ordering::Release);
                    session.revoke();
                    connection.close(1u32.into(), b"installed Work stopping");
                    execution.await
                },
                result = &mut execution => result,
            };
            // Never print native/provider errors: they may contain private data.
            // Fixed classifications retain the failure without discarding it.
            eprintln!(
                "installed Work executor ended: {}",
                execution_outcome(&result)
            );
            session.revoke();
            connection.close(1u32.into(), b"installed Work ended");
            return true;
        }
        if let Some(driver) = driver {
            tokio::select! {
                _ = serving => {},
                _ = drive::run(self.clone(), session.clone(), driver, pin.remote_router.clone()) => {
                    session.revoke();
                    connection.close(1u32.into(), b"work driver ended");
                }
            }
        } else {
            serving.await;
        }
        false
    }
}
#[cfg(feature = "installed-work-host")]
fn execution_outcome(result: &crate::Result<()>) -> &'static str {
    match result {
        Ok(()) => "completed",
        Err(Error::Denied) => "permission_denied",
        Err(Error::DeadlineExceeded) => "deadline_exceeded",
        Err(Error::WorkReceiverBusy) => "receiver_busy",
        Err(Error::Storage(_)) => "storage_unavailable",
        Err(Error::Encoding(_)) => "invalid_encoding",
        Err(_) => "unavailable",
    }
}
#[cfg(all(test, feature = "installed-work-host"))]
#[test]
fn executor_outcome_never_formats_private_error() {
    let private = serde_json::from_str::<Value>("private provider response").unwrap_err();
    assert_eq!(
        execution_outcome(&Err(Error::Encoding(private))),
        "invalid_encoding"
    );
    assert_eq!(execution_outcome(&Ok(())), "completed");
    assert_eq!(execution_outcome(&Err(Error::Denied)), "permission_denied");
    assert_eq!(
        execution_outcome(&Err(Error::DeadlineExceeded)),
        "deadline_exceeded"
    );
    assert_eq!(
        execution_outcome(&Err(Error::WorkReceiverBusy)),
        "receiver_busy"
    );
}
fn enrollment(pin: &PeerLinkPin, outbound: bool) -> Value {
    let (sender, receiver) = if outbound {
        (&pin.local_router, &pin.remote_router)
    } else {
        (&pin.remote_router, &pin.local_router)
    };
    json!({"method":"peer.enroll","correlation_id":"dddddddddddddddddddddddddddddddd","household":pin.household,"sender":sender,"receiver":receiver,"attending":pin.attending,"offer":{"versions":["0.1"]}})
}
impl Service {
    fn enrollment_offer(&self, pin: &PeerLinkPin) -> Value {
        let mut request = enrollment(pin, true);
        if self.supports_work_clock() {
            request["offer"]["versions"] = json!(["0.3", "0.1"]);
        }
        request
    }
}
impl PeeringHandler for Service {
    fn supports_work_clock(&self) -> bool {
        #[cfg(feature = "installed-work-host")]
        if self.executor.is_some() {
            return true;
        }
        self.work_clock.is_some()
    }
    fn handle_work_clock<'a>(
        &'a self,
        binding: coglet_proto::peering::PeeringBinding,
        coglet: &'a str,
        request: &'a str,
        pin: &'a str,
    ) -> Pin<
        Box<
            dyn Future<
                    Output = std::result::Result<
                        coglet_proto::peering::PeerClockSample,
                        coglet_proto::transport::TransportError,
                    >,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(self.original_work_sample(binding, coglet, request, pin))
    }
    fn handle_enroll<'a>(
        &'a self,
        ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            let Ok(_permit) = self.operations.try_acquire() else {
                return peer_failure(
                    request["correlation_id"].as_str().unwrap_or_default(),
                    "resource_exhausted",
                    true,
                );
            };
            self.router.handle_enroll(ctx, request).await
        })
    }
    fn handle_route<'a>(
        &'a self,
        ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            let corr = request["correlation_id"].as_str().unwrap_or_default();
            // Installed private ingress stays disabled until synchronous revoke/write fencing is qualified.
            // An omitted claim on a retained private route is independently refused by PeeringRouter.
            if request.get("private").is_some() {
                return peer_failure(corr, "permission_denied", false);
            }
            let Ok(_permit) = self.operations.try_acquire() else {
                return peer_failure(corr, "resource_exhausted", true);
            };
            #[cfg(feature = "installed-work-host")]
            let router =
                if let Some(executor) = self.executor.as_ref().and_then(|e| e.for_peer(ctx.peer)) {
                    let source = executor.clock.clone();
                    PeeringRouter::new(
                        self.local,
                        self.router.store().clone(),
                        Arc::new(move || source.observe().ok().map(|s| s.logical_us())),
                        Arc::new(|| true),
                        PeeringLimits::default(),
                    )
                } else {
                    self.router.clone()
                };
            #[cfg(not(feature = "installed-work-host"))]
            let router = self.router.clone();
            let reply = router.handle_route(ctx, request).await;
            if reply["method"] == "peer.accepted" {
                let store = self.router.store().clone();
                // Bounded off-reactor custody only. Never assign/complete without a real consumer.
                // Unrelated heads remain untouched; poison/error stops this pass, never clears/replays.
                let _ = tokio::task::spawn_blocking(move || {
                    let mut store = store.lock().map_err(|_| Error::Unavailable)?;
                    for _ in 0..64 {
                        use rusqlite::OptionalExtension;
                        let public_head: Option<bool> = store.db.query_row("SELECT private_json IS NULL FROM peering_inbox ORDER BY id LIMIT 1", [], |r| r.get(0)).optional()?;
                        if public_head != Some(true) { break; }
                        if matches!(store.work_router_ingest_inbox(true)?, Ingested::Nothing) { break; }
                    }
                    Ok::<_, Error>(())
                }).await;
            }
            reply
        })
    }
}
