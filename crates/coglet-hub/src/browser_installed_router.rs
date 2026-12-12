//! Finite, explicitly driven local WorkRouter owner over actual runtime sessions.
//!
//! This is not activation, a reconnecting service, a consent broker or an
//! executor callback. The supervisor retains enrollment, browser actuation and
//! provider disclosure. No request/report payload or action ID enters this API.
//! Browser effects use only runtime-owned original attempts and Store polls.
//! This owner still requires upper typed-actuator/provider/lifecycle qualification;
//! it does not activate installed browser work by itself.
use crate::work_router::{AdapterEpoch, AdapterNow, MAX_ITEMS, WitnessPin, WorkClock, WorkRole};
use crate::{Error, Result, Store, memory_boundary::Witness};
use coglet_runtime::browser_work::{BrowserRegistration, BrowserRouterSession};
use coglet_runtime::socket::BrowserWorkAdapterSession;
use coglet_runtime::{DeviceHandler, RuntimeService};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const CATALOG: &[u8] = include_bytes!("../../../spec/catalogs/intent.catalog.v2.json");
const LEASE_US: u64 = 30_000_000;

#[derive(Clone, Copy)]
enum Stage {
    Admitted,
    AwaitingApproval,
    #[cfg(feature = "browser-provider-native")]
    Refused,
    Approved,
    Received,
    Complete,
    Returned,
}

#[derive(Clone, Copy)]
enum Phase {
    OriginWake,
    OriginAction,
    ExecutorWake,
    ExecutorCompletion,
    Effect,
    Receiver,
}

/// Sole owner of two attached intent sessions, one original browser channel,
/// and one Store writer. Call `poll` on bounded blocking execution; native wakes
/// use one bounded worker while the sole control/cursor owner keeps polling.
/// Errors retire the channel. A replacement owner must not redispatch
/// an uncertain browser effect. Receiver reconciliation uses retained receipts.
pub struct BrowserInstalledRouter {
    store: Option<Store>,
    #[cfg(feature = "browser-installed-host")]
    remote: Option<remote::Remote>,
    origin: BrowserRouterSession,
    executor: BrowserRouterSession,
    browser: BrowserWorkAdapterSession,
    registration: BrowserRegistration,
    origin_witness: Witness,
    executor_witness: Witness,
    requests: BTreeMap<String, Stage>,
    dispatch: Option<coglet_runtime::browser_work::BrowserDispatchAttempt>,
    until: Instant,
    retired: bool,
    boundary: &'static str,
    phase: Phase,
}

// Structural Store reconstruction only; the caller additionally retains the
// exact current runtime/session/lifetime guards. This is NOT signed admission.
fn administrator_stored_action(
    store: &Store,
    owner: &str,
    executor: &str,
    request: &str,
) -> Result<Value> {
    let original = store
        .work_adapter_action(owner, request)?
        .ok_or(Error::Denied)?;
    let action = &original.envelope["act"]["action"];
    if !original.accepted
        || original.capability != "intent.request"
        || action["capability"] != "intent.request"
        || action["coglet"] != owner
        || action["id"] != request
        || action["args"]["request"] != request
        || action["args"]["owner"] != owner
        || action["args"]["executor"] != executor
        || action["args"]["kind"] != "do"
        || action["args"]["app"] != "browser"
    {
        return Err(Error::Denied);
    }
    Ok(action.clone())
}

#[cfg(all(test, feature = "browser-provider-native"))]
#[path = "browser_administrator_store_tests.rs"]
mod administrator_tests;

fn sample(runtime: &RuntimeService) -> Result<AdapterNow> {
    let logical = runtime
        .supervised_clock_mapping()
        .map_err(|_| Error::Unavailable)?
        .0;
    let unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::DeadlineExceeded)?
        .as_secs();
    Ok(AdapterNow {
        adapter_us: Some(logical),
        work: WorkClock {
            unix_s: Some(unix),
            logical_us: Some(logical),
        },
    })
}

fn now(session: &BrowserRouterSession) -> Result<AdapterNow> {
    let service = session.service();
    let runtime = service.lock().map_err(|_| Error::Unavailable)?;
    sample(&runtime)
}

fn send(session: &mut BrowserRouterSession, message: Value) -> Result<()> {
    session.send(&message).map_err(|_| Error::Unavailable)
}

#[cfg(feature = "browser-installed-host")]
#[path = "browser_installed_remote.rs"]
mod remote;

fn capabilities() -> Result<Vec<Value>> {
    if hex::encode(Sha256::digest(CATALOG)) != coglet_types_current::browser_work::INTENT_PIN {
        return Err(Error::Unavailable);
    }
    let catalog: Value = serde_json::from_slice(CATALOG)?;
    let mut entries = Vec::new();
    for (name, resources) in catalog["entries"].as_object().ok_or(Error::Invalid)? {
        let mut entry = json!({"name":name,"events":[],"reads":[],"actions":[],
            "exclusive":resources,"schemas":{}});
        for (operation, spec) in catalog["operations"].as_object().ok_or(Error::Invalid)? {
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
                .push(json!(operation));
            entry["schemas"][operation] = spec["input"].clone();
        }
        entries.push(entry);
    }
    Ok(entries)
}

/// Burn the Store epoch BEFORE any negotiation/grant. Failed negotiation cannot
/// reuse it. Correlations are metadata derived from that durable unique epoch.
fn negotiate(
    store: &mut Store,
    session: &mut BrowserRouterSession,
    witness: &Witness,
    role: WorkRole,
) -> Result<()> {
    let surface = session.session().surface().to_owned();
    let previous = store
        .work_adapter_surface_state(&surface)?
        .map_or(0, |(e, _)| e);
    let epoch = previous
        .max(session.session().grant_epoch())
        .checked_add(1)
        .ok_or(Error::Full)?;
    let start = now(session)?.adapter_us.ok_or(Error::DeadlineExceeded)?;
    let expires = start.checked_add(LEASE_US).ok_or(Error::DeadlineExceeded)?;
    store.work_adapter_pin_epoch(&AdapterEpoch {
        surface: surface.clone(),
        role,
        coglet: witness.target.clone(),
        grant_epoch: epoch,
        expires_us: expires,
        witness: WitnessPin::of(witness),
    })?;
    negotiate_at(session, witness, role, epoch, start, expires)
}
fn negotiate_at(session: &mut BrowserRouterSession, witness: &Witness, role: WorkRole,
    epoch: u64, start: u64, expires: u64) -> Result<()> {
    let surface = session.session().surface().to_owned();
    let corr = |part: &str| {
        hex::encode(
            &Sha256::digest(format!("coglet/installed-work/{surface}/{epoch}/{part}").as_bytes())
                [..16],
        )
    };
    send(
        session,
        json!({"type":"hello","body":{"surface":surface,
        "offer":{"versions":["0.2","0.1"]},"clock":start,"correlation_id":corr("hello")}}),
    )?;
    let clock = now(session)?.adapter_us.ok_or(Error::DeadlineExceeded)?;
    send(
        session,
        json!({"type":"capabilities","body":{"revision":1,
        "clock":clock,"entries":capabilities()?,"correlation_id":corr("catalog")}}),
    )?;
    let operations = match role {
        WorkRole::Origin => vec!["intent.report", "intent.request", "intent.cancel"],
        WorkRole::Executor => vec!["intent.assign", "intent.complete"],
    };
    send(
        session,
        json!({"type":"grants","body":{"epoch":epoch,"entries":[{
        "coglet":witness.target,"operations":operations,"resources":[],"expires":expires}],
        "correlation_id":corr("grants")}}),
    )?;
    if session.session().is_closed() || session.session().grant_epoch() != epoch {
        return Err(Error::Denied);
    }
    Ok(())
}

impl BrowserInstalledRouter {
    /// Retire all original entry channels before ordinary cancellation/teardown.
    /// This is not proof of rollback or of a completed browser effect.
    pub fn close(&mut self) {
        self.retired = true;
        if let Some(mut attempt) = self.dispatch.take() {
            attempt.retire();
        }
        self.origin.close();
        self.executor.close();
        self.browser.close();
    }

    /// The handler must own these EXACT services; its clock-origin verification
    /// is performed here, not accepted as a caller-supplied boolean. Independent
    /// clock readings are never compared to infer a shared epoch.
    #[allow(clippy::too_many_arguments)]
    pub async fn open(
        mut store: Store,
        handler: &DeviceHandler,
        household: &str,
        mut origin: BrowserRouterSession,
        mut executor: BrowserRouterSession,
        mut browser: BrowserWorkAdapterSession,
        registration: BrowserRegistration,
        origin_witness: Witness,
        executor_witness: Witness,
        lifetime: Duration,
    ) -> Result<Self> {
        if lifetime.is_zero()
            || lifetime > Duration::from_micros(LEASE_US)
            || origin_witness.target == executor_witness.target
            || registration.binding().browser_executor != executor_witness.target
            || browser.session().surface() != registration.binding().browser_adapter
            || origin.session().surface() == executor.session().surface()
            || executor.session().surface() == browser.session().surface()
        {
            return Err(Error::Denied);
        }
        let os = origin.service();
        let es = executor.service();
        let expected_o = handler
            .share_service(&origin_witness.target)
            .ok_or(Error::Unavailable)?;
        let expected_e = handler
            .share_service(&executor_witness.target)
            .ok_or(Error::Unavailable)?;
        if !Arc::ptr_eq(&os, &expected_o)
            || !Arc::ptr_eq(&es, &expected_e)
            || Arc::ptr_eq(&os, &es)
            || !browser.session().belongs_to_service(&es)
        {
            return Err(Error::Denied);
        }
        let until = Instant::now()
            .checked_add(lifetime)
            .ok_or(Error::DeadlineExceeded)?;
        {
            let verify =
                handler.verify_browser_clock_origin(&origin_witness.target, registration.binding());
            tokio::pin!(verify);
            loop {
                tokio::select! {
                    result = &mut verify => { result.map_err(|_| Error::Denied)?; break; }
                    _ = tokio::time::sleep(Duration::from_millis(10)) => {
                        if Instant::now() >= until { browser.close(); return Err(Error::DeadlineExceeded); }
                        let _ = browser.poll_receive().map_err(|_| Error::Unavailable)?;
                        let _ = browser.poll_control().map_err(|_| Error::Unavailable)?;
                    }
                }
            }
        }
        store.work_browser_pin_local_pair(
            household,
            &origin_witness,
            &executor_witness,
            &registration,
            &now(&origin)?.work,
        )?;
        negotiate(&mut store, &mut origin, &origin_witness, WorkRole::Origin)?;
        negotiate(
            &mut store,
            &mut executor,
            &executor_witness,
            WorkRole::Executor,
        )?;
        {
            let mut runtime = es.lock().map_err(|_| Error::Unavailable)?;
            runtime
                .install_browser_work_boundary(&registration)
                .map_err(|_| Error::Denied)?;
            let time = sample(&runtime)?
                .work
                .logical_us
                .ok_or(Error::DeadlineExceeded)?;
            runtime
                .browser_execution_readiness(
                    &registration,
                    executor.session(),
                    browser.session(),
                    time,
                )
                .map_err(|_| Error::Denied)?;
        }
        Ok(Self {
            store: Some(store),
            #[cfg(feature = "browser-installed-host")]
            remote: None,
            origin,
            executor,
            browser,
            registration,
            origin_witness,
            executor_witness,
            requests: BTreeMap::new(),
            dispatch: None,
            until,
            retired: false,
            boundary: "opened",
            phase: Phase::OriginWake,
        })
    }

    /// At most one inbound browser frame and one finite owner phase. Service
    /// original health/control between native wakes and Store transitions, not
    /// only outside their accumulated health-blind latency. No waiting,
    /// reconnect, arbitrary payload input or
    /// provider return. `true` means local intent/receiver progress, NOT an effect
    /// succeeded or Face consumed a report.
    pub fn poll(&mut self) -> Result<bool> {
        if self.retired {
            return Err(Error::Unavailable);
        }
        let result = self.poll_inner();
        if result.is_err() {
            // Revoke the original entry live bits without joining a blocked guest.
            self.close();
        }
        result
    }

    /// Fixed local diagnostic only. Contains no request, origin, payload or
    /// private error; never a provider result or authority/recovery token.
    pub fn last_boundary(&self) -> &'static str {
        self.boundary
    }

    fn poll_inner(&mut self) -> Result<bool> {
        if Instant::now() >= self.until {
            return Err(Error::DeadlineExceeded);
        }
        // An idle owner has no request on which the effect/receipt guards can
        // observe Stop or a code transition. Retire before receiving/publishing
        // anything even in that case; a no-op guest wake is not liveness proof.
        self.boundary = "current_owners";
        #[cfg(feature = "browser-installed-host")]
        if let Some(remote) = &self.remote { remote.check_link()?; }

        for session in [&self.origin, &self.executor] {
            session.check_current().map_err(|_| Error::Unavailable)?;
        }
        // These methods acquire their own runtime locks. Never call under es/os.
        // Drain a finite batch before a guest wake; one frame per phase can
        // accumulate health/accept/outcome backlog. Preserve all transport
        // deadlines and yield without running a guest when the batch is full.
        for index in 0..8 {
            self.boundary = "browser_receive";
            let received = self
                .browser
                .poll_receive()
                .map_err(|_| Error::Unavailable)?;
            self.boundary = "browser_control";
            let _ = self
                .browser
                .poll_control()
                .map_err(|_| Error::Unavailable)?;
            // Pending may mean an original action cursor suppresses control;
            // keep its guarded effect phase reachable so that cursor can resume.
            if received.is_pending() {
                break;
            }
            if index == 7 {
                return Ok(false);
            }
        }
        self.boundary = "heartbeat";
        self.heartbeat()?;
        match self.phase {
            Phase::OriginWake => {
                self.boundary = "origin_wake";
                if self.origin.poll_guest().map_err(|_| Error::Unavailable)? {
                    self.phase = Phase::OriginAction;
                }
                Ok(false)
            }
            Phase::OriginAction => {
                self.boundary = "origin_action";
                let mut progressed = false;
                if let Some(act) = self.origin.next_act().map_err(|_| Error::Unavailable)? {
                    self.origin_act(&act)?;
                    progressed = true;
                }
                self.phase = Phase::ExecutorWake;
                Ok(progressed)
            }
            Phase::ExecutorWake => {
                self.boundary = "executor_wake";
                if self.executor.poll_guest().map_err(|_| Error::Unavailable)? {
                    self.phase = Phase::ExecutorCompletion;
                }
                Ok(false)
            }
            Phase::ExecutorCompletion => {
                self.boundary = "executor_completion";
                let mut progressed = false;
                if let Some(act) = self
                    .executor
                    .next_completion(&self.registration, self.browser.session())
                    .map_err(|_| Error::Unavailable)?
                {
                    self.executor_act(&act)?;
                    progressed = true;
                }
                self.phase = Phase::Effect;
                Ok(progressed)
            }
            Phase::Effect => {
                self.boundary = "browser_effect";
                let progressed = self.poll_effect()?;
                self.phase = Phase::Receiver;
                Ok(progressed)
            }
            Phase::Receiver => {
                let service = self.executor.service();
                let runtime = service.lock().map_err(|_| Error::Unavailable)?;
                let next = self.requests.iter().find_map(|(id, stage)| match stage {
                    Stage::Admitted | Stage::Approved | Stage::Complete => {
                        Some((id.clone(), *stage))
                    }
                    // Retained receiver custody permits reconciliation only;
                    // it never substitutes for consent to a new admission.
                    Stage::AwaitingApproval if runtime.browser_assignment_receipt(id).is_ok() => {
                        Some((id.clone(), *stage))
                    }
                    Stage::AwaitingApproval | Stage::Received | Stage::Returned => None,
                    #[cfg(feature = "browser-provider-native")]
                    Stage::Refused => None,
                });
                drop(runtime);
                let mut progressed = false;
                if let Some((id, stage)) = next {
                    self.boundary = "receiver_transition";
                    self.advance(&id, stage)?;
                    progressed = true;
                }
                self.phase = Phase::OriginWake;
                Ok(progressed)
            }
        }
    }

    /// IDs of ordinary Store-admitted requests whose recipient has not entered.
    /// Metadata only: observation creates neither execution consent nor an ack.
    pub fn awaiting_execution_approval(&self) -> Vec<String> {
        self.requests
            .iter()
            .filter(|(_, stage)| matches!(stage, Stage::AwaitingApproval))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Reconstruct only this lifetime's ordinary Store-admitted original. This
    /// observation grants nothing; administrator IPC never supplies assignments.
    #[cfg(feature = "browser-provider-native")]
    pub(crate) fn administrator_original(&self, request: &str) -> Result<Value> {
        #[cfg(feature = "browser-installed-host")]
        if self.remote.is_some() { return self.remote_original(request); }
        if self.retired || Instant::now() >= self.until || !self.requests.contains_key(request) {
            return Err(Error::Denied);
        }
        self.origin
            .check_current()
            .map_err(|_| Error::Unavailable)?;
        self.executor
            .check_current()
            .map_err(|_| Error::Unavailable)?;
        let action = administrator_stored_action(
            self.store.as_ref().ok_or(Error::Unavailable)?,
            &self.origin_witness.target,
            &self.executor_witness.target,
            request,
        )?;
        let service = self.origin.service();
        let runtime = service.lock().map_err(|_| Error::Unavailable)?;
        runtime
            .check_browser_origin_work(
                self.origin.session(),
                request,
                sample(&runtime)?
                    .work
                    .logical_us
                    .ok_or(Error::DeadlineExceeded)?,
            )
            .map_err(|_| Error::Denied)?;
        Ok(action.clone())
    }

    /// Explicit refusal must also suppress receipt reconciliation. It grants
    /// nothing and does not synthesize a guest report. Existing entered custody
    /// is fenced before this router can select another physical effect poll.
    #[cfg(feature = "browser-provider-native")]
    pub(crate) fn refuse_private_execution(&mut self, request: &str) -> Result<()> {
        self.administrator_original(request)?;
        if !matches!(self.requests.get(request), Some(Stage::AwaitingApproval)) {
            return Err(Error::Denied);
        }
        let service = self.executor.service();
        let mut runtime = service.lock().map_err(|_| Error::Unavailable)?;
        if runtime.browser_assignment_receipt(request).is_ok() {
            runtime
                .fence_browser_work(request)
                .map_err(|_| Error::Denied)?;
        }
        self.requests.insert(request.to_owned(), Stage::Refused);
        Ok(())
    }

    /// Independent disclosure for the authenticated ORIGINAL provider destination.
    /// Neither the IPC caller nor a Store row can nominate a replacement endpoint.
    #[cfg(feature = "browser-provider-native")]
    pub(crate) fn provision_original_disclosure(
        &mut self,
        request: &str,
        destination: &coglet_runtime::browser_work::BrowserProviderDestination,
    ) -> Result<()> {
        let original = self.administrator_original(request)?;
        let service = self.origin.service();
        let mut runtime = service.lock().map_err(|_| Error::Unavailable)?;
        let time = sample(&runtime)?
            .work
            .logical_us
            .ok_or(Error::DeadlineExceeded)?;
        #[cfg(feature = "browser-installed-host")]
        if let Some(remote) = &self.remote {
            if runtime
                .original_browser_provider_destination(&original)
                .map_err(|_| Error::Denied)?
                != destination
            {
                return Err(Error::Denied);
            }
            return remote
                .with_current(|_| {
                    let time = runtime.supervised_clock_mapping()?.0;
                    runtime.check_browser_origin_work(self.origin.session(), request, time)?;
                    runtime.provision_browser_provider_disclosure(request, destination, time)
                })
                .map_err(|_| Error::Denied);
        }
        let _ = original;
        runtime
            .provision_browser_provider_disclosure(request, destination, time)
            .map_err(|_| Error::Denied)
    }

    /// Trusted-local administrator decision for ONE already admitted original
    /// request. Never call automatically from config, a guest/provider request,
    /// registration or a receipt. This grants only private execution, not any
    /// operation or provider disclosure; the existing runtime WAL owns consent.
    /// No caller-supplied assignment, URL, correlation or result is accepted.
    pub fn provision_private_execution(&mut self, request: &str) -> Result<()> {
        if self.retired
            || Instant::now() >= self.until
            || !matches!(self.requests.get(request), Some(Stage::AwaitingApproval))
        {
            return Err(Error::Denied);
        }
        self.origin
            .check_current()
            .map_err(|_| Error::Unavailable)?;
        self.executor
            .check_current()
            .map_err(|_| Error::Unavailable)?;
        let action = self.original_for_execution(request)?;
        if action["coglet"] != self.origin_witness.target
            || action["id"] != request
            || action["args"]["request"] != request
        {
            return Err(Error::Denied);
        }
        let os = self.origin.service();
        let origin = os.lock().map_err(|_| Error::Unavailable)?;
        origin
            .check_browser_origin_work(
                self.origin.session(),
                request,
                sample(&origin)?
                    .work
                    .logical_us
                    .ok_or(Error::DeadlineExceeded)?,
            )
            .map_err(|_| Error::Denied)?;
        let es = self.executor.service();
        let mut executor = es.lock().map_err(|_| Error::Unavailable)?;
        // Only the immutable request/correlation are copied. The runtime checks
        // its own exact config/source/registration, epochs, policy and deadline.
        let assignment = json!({"source":self.executor.session().surface(),
            "kind":"intent.assign", "payload":action["args"],
            "correlation_id":action["correlation_id"]});
        let mut provision = || {
            executor.provision_browser_private_execution(
                &self.registration,
                self.executor.session(),
                self.browser.session(),
                &assignment,
                executor.supervised_clock_mapping()?.0,
            )
        };
        #[cfg(feature = "browser-installed-host")]
        if let Some(remote) = &self.remote {
            origin
                .original_browser_provider_destination(&action)
                .map_err(|_| Error::Denied)?;
            remote
                .with_current(|_| {
                    origin.check_browser_origin_work(
                        self.origin.session(),
                        request,
                        origin.supervised_clock_mapping()?.0,
                    )?;
                    provision()
                })
                .map_err(|_| Error::Denied)?;
        } else {
            provision().map_err(|_| Error::Denied)?;
        }
        #[cfg(not(feature = "browser-installed-host"))]
        provision().map_err(|_| Error::Denied)?;
        self.requests.insert(request.to_owned(), Stage::Approved);
        Ok(())
    }

    /// Poll the exclusive original provider cursor under this router's selected
    /// Store pair. No result payload, replacement connection or caller clock is
    /// accepted. Runtime owners are locked before the sole Store writer; every
    /// physical progress poll re-enters both current authorization windows.
    #[cfg(feature = "browser-provider-native")]
    pub fn poll_provider(
        &mut self,
        publication: &mut coglet_runtime::InstalledBrowserPublication<'_>,
        cx: &mut std::task::Context<'_>,
    ) -> Result<std::task::Poll<std::io::Result<bool>>> {
        if self.retired || Instant::now() >= self.until {
            publication.abort();
            return Err(Error::Unavailable);
        }
        // A live remote channel/retained ACK is not a current canonical Store
        // writer guard. Keep publication unavailable until that race is resolved.
        #[cfg(feature = "browser-installed-host")]
        if self.remote.is_some() {
            publication.abort();
            return Err(Error::Unavailable);
        }
        #[cfg(feature = "browser-installed-host")]
        if let Some(remote) = &self.remote {
            if let Err(error) = remote.check_link() {
                publication.abort();
                return Err(error);
            }
            // Stop can arrive while the original provider cursor waits for TCP.
            for index in 0..8 {
                match self.browser.poll_receive() {
                    Ok(std::task::Poll::Pending) => break,
                    Ok(std::task::Poll::Ready(())) if index == 7 => {
                        return Ok(std::task::Poll::Pending);
                    }
                    Ok(std::task::Poll::Ready(())) => (),
                    Err(_) => {
                        publication.abort();
                        return Err(Error::Unavailable);
                    }
                }
            }
        }
        let binding = self.registration.binding();
        let owner = &self.origin_witness;
        let result = publication.poll_with_store_boundary(cx, |native| {
            if native.owner() != owner.target
                || native.executor() != self.executor_witness.target
                || native.binding() != binding
            {
                return Err("permission_denied".into());
            }
            let original = native.request()?;
            #[cfg(feature = "browser-installed-host")]
            if let Some(remote) = &self.remote {
                let denied = "permission_denied";
                let request = original["request"].as_str().ok_or(denied)?;
                let action = remote.original_action(request).ok_or(denied)?;
                let deadline = original["deadline"].as_u64().ok_or(denied)?;
                if !matches!(self.requests.get(request), Some(Stage::Returned))
                    || action["args"] != original
                    || native.owner_generation() != owner.delegation_generation
                    || native.executor_generation() != self.executor_witness.delegation_generation
                {
                    return Err(denied.into());
                }
                return remote.with_current(|current| {
                    native.poll_receiver(
                        &self.registration,
                        self.origin.session(),
                        self.executor.session(),
                        self.browser.session(),
                        &|_, origin_now, executor_now| {
                            if Instant::now() >= self.until
                                || origin_now >= deadline
                                || executor_now >= deadline
                            {
                                return Err("deadline_exceeded".into());
                            }
                            current()
                        },
                    )
                });
            }
            let ready = native.readiness()?;
            let initial = native.sample()?;
            self.store.as_mut().ok_or_else(|| Error::Unavailable.to_string())?
                .work_browser_poll_provider(
                    owner,
                    &original,
                    native.owner_generation(),
                    native.executor_generation(),
                    &ready,
                    initial,
                    |check| native.poll(check),
                )
                .map_err(|e| e.to_string())?
        });
        result.map_err(|_| Error::Denied)
    }

    fn poll_effect(&mut self) -> Result<bool> {
        // Receiver authority cannot serialize a remote Store fence with this
        // physical write. Never substitute liveness for canonical currentness.
        #[cfg(feature = "browser-installed-host")]
        if self.remote.is_some() {
            return Err(Error::Unavailable);
        }
        // Native guest wakes may queue public health after the earlier control
        // poll. Drain at most one original control frame BEFORE taking runtime
        // locks or preparing a cursor. Backpressure is not channel retirement,
        // receiver acknowledgement or permission to bypass the guarded writer.
        self.boundary = "browser_effect_control";
        let _ = self
            .browser
            .poll_control()
            .map_err(|_| Error::Unavailable)?;
        if self.browser.has_pending_control() {
            return Ok(false);
        }
        // A single original connection cannot interleave different action frames.
        // Retain the SAME opaque cursor across Pending, never reserve a second
        // attempt or fall back to the generic/private runtime dispatch pump.
        let selected = if self.dispatch.is_none() {
            let mut selected = None;
            for (request, stage) in &self.requests {
                if matches!(stage, Stage::Received)
                    && let Some(action) = self
                        .executor
                        .pending_effect(request)
                        .map_err(|_| Error::Denied)?
                {
                    selected = Some((request.clone(), action));
                    break;
                }
            }
            selected
        } else {
            None
        };
        if self.dispatch.is_none() && selected.is_none() {
            return Ok(false);
        }
        let os = self.origin.service();
        let origin = os.lock().map_err(|_| Error::Unavailable)?;
        let es = self.executor.service();
        let mut runtime = es.lock().map_err(|_| Error::Unavailable)?;
        let request = self
            .dispatch
            .as_ref()
            .map(|a| a.request().to_owned())
            .or_else(|| selected.as_ref().map(|(r, _)| r.clone()))
            .ok_or(Error::Invalid)?;
        origin
            .check_browser_origin_work(
                self.origin.session(),
                &request,
                sample(&origin)?
                    .work
                    .logical_us
                    .ok_or(Error::DeadlineExceeded)?,
            )
            .map_err(|_| Error::Denied)?;
        self.boundary = "browser_prepare";
        #[cfg(feature = "browser-installed-host")]
        let remote_effect = if let Some(remote) = &self.remote {
            remote.check_assignment(&request)?;
            let original = remote.original_action(&request).ok_or(Error::Denied)?;
            if runtime
                .browser_work_request(&request)
                .map_err(|_| Error::Denied)?
                != original["args"]
            {
                return Err(Error::Denied);
            }
            let destination = origin
                .original_browser_provider_destination(original)
                .map_err(|_| Error::Denied)?;
            Some((remote, destination))
        } else {
            None
        };
        if let Some((request, action)) = selected {
            #[cfg(feature = "browser-installed-host")]
            if let Some((remote, destination)) = remote_effect {
                self.dispatch = Some(
                    remote
                        .with_current(|_| {
                            origin.check_installed_browser_disclosure(&request, destination)?;
                            runtime.prepare_browser_work_dispatch(
                                &self.registration,
                                self.executor.session(),
                                self.browser.session(),
                                &request,
                                &action,
                                runtime.supervised_clock_mapping()?.0,
                            )
                        })
                        .map_err(|_| Error::Denied)?,
                );
                return Ok(false);
            }
            self.dispatch = Some(self.store.as_mut().ok_or(Error::Unavailable)?.work_browser_prepare_dispatch_current(
                &self.executor_witness,
                &request,
                &action,
                &mut runtime,
                &self.registration,
                self.executor.session(),
                self.browser.session(),
                |runtime| sample(runtime).map(|n| n.work).unwrap_or_default(),
            )?);
            // Preparation hashes the actual installed artifact under current
            // Store/runtime custody. Yield before the independent physical poll
            // so original health/control is serviced again; the opaque attempt
            // grants nothing and EVERY later poll re-enters all current guards.
            return Ok(false);
        }
        let attempt = self.dispatch.as_mut().ok_or(Error::Invalid)?;
        self.boundary = "browser_cursor";
        let (browser, mut writer) = self.browser.dispatch_parts(attempt).map_err(|error| {
            self.boundary = match error.as_str() {
                "unavailable: browser control output pending" => "browser_cursor_control_pending",
                "unavailable: browser channel retired" => "browser_cursor_retired",
                "permission_denied: browser attempt retired or wrong original adapter" => {
                    "browser_cursor_attempt"
                }
                "permission_denied: original browser cursor mismatch" => "browser_cursor_mismatch",
                "permission_denied: browser cursor belongs to another channel" => {
                    "browser_cursor_channel"
                }
                _ => "browser_cursor_authority",
            };
            Error::Unavailable
        })?;
        let permit = runtime
            .browser_dispatch_write_permit(
                &self.registration,
                self.executor.session(),
                browser,
                attempt,
            )
            .and_then(|p| p.with_origin(&origin, self.origin.session()))
            .map_err(|_| Error::Denied)?;
        self.boundary = "browser_poll";
        let result = match self.store.as_mut() {
            Some(store) => store.work_browser_poll_dispatch(
                &self.executor_witness,
                &runtime,
                &self.registration,
                self.executor.session(),
                browser,
                attempt,
                || sample(&runtime).map(|n| n.work).unwrap_or_default(),
                |bytes, recheck| writer.poll_write(&permit, bytes, recheck),
            )?,
            #[cfg(feature = "browser-installed-host")]
            None => {
                let (remote, destination) = remote_effect.ok_or(Error::Unavailable)?;
                remote
                    .with_current(|current| {
                        origin.check_installed_browser_disclosure(&request, destination)?;
                        runtime.poll_browser_work_dispatch(
                            &self.registration,
                            self.executor.session(),
                            browser,
                            attempt,
                            runtime.supervised_clock_mapping()?.0,
                            |bytes| {
                                writer.poll_write(&permit, bytes, &mut || {
                                    if Instant::now() >= self.until {
                                        return Err(std::io::ErrorKind::TimedOut.into());
                                    }
                                    origin
                                        .check_installed_browser_disclosure(&request, destination)
                                        .and_then(|()| current())
                                        .map_err(|_| std::io::ErrorKind::PermissionDenied.into())
                                })
                            },
                        )
                    })
                    .map_err(|_| Error::Denied)?
            }
            #[cfg(not(feature = "browser-installed-host"))]
            None => return Err(Error::Unavailable),
        };
        match result {
            std::task::Poll::Ready(Ok(true)) => {
                self.dispatch = None;
                Ok(true)
            }
            std::task::Poll::Ready(Ok(false)) | std::task::Poll::Pending => Ok(false),
            std::task::Poll::Ready(Err(error)) => {
                self.boundary = match error.to_string().as_str() {
                    "original browser write fenced" => "browser_poll_cursor_fenced",
                    "original browser authority fenced" => "browser_poll_authority_fenced",
                    "original Store browser authority fenced" => "browser_poll_store_fenced",
                    _ => "browser_poll_transport",
                };
                Err(Error::Unavailable)
            }
        }
    }

    fn heartbeat(&mut self) -> Result<()> {
        for session in [&mut self.origin, &mut self.executor] {
            let clock = now(session)?.adapter_us.ok_or(Error::DeadlineExceeded)?;
            let correlation = hex::encode(
                &Sha256::digest(
                    format!(
                        "installed-work/health/{}/{clock}",
                        session.session().surface()
                    )
                    .as_bytes(),
                )[..16],
            );
            send(
                session,
                json!({"type":"health","body":{"state":"ready", "clock":clock,
                "pending":0,"correlation_id":correlation}}),
            )?;
        }
        Ok(())
    }

    fn origin_act(&mut self, act: &Value) -> Result<()> {
        #[cfg(feature = "browser-installed-host")]
        if self.remote.is_some() { return self.remote_act(WorkRole::Origin, act); }
        let action = &act["action"];
        let capability = action["capability"].as_str().ok_or(Error::Invalid)?;
        if !matches!(capability, "intent.request" | "intent.cancel") {
            return Err(Error::Denied);
        }
        let request = action["args"]["request"]
            .as_str()
            .ok_or(Error::Invalid)?
            .to_owned();
        let surface = self.origin.session().surface().to_owned();
        // Exact historical retries are metadata-only and must not re-fence work.
        let old = self.store.as_mut().ok_or(Error::Unavailable)?.work_adapter_lookup(&surface, act)?;
        if old.is_none() && capability == "intent.cancel" {
            self.fence_cancel(action, &request)?;
        }
        let outcome = match old {
            Some(old) => old,
            None => self.store.as_mut().ok_or(Error::Unavailable)?.work_adapter_act(
                &surface,
                &self.origin_witness,
                act,
                &now(&self.origin)?,
            )?,
        };
        Self::answer(self.store.as_mut().ok_or(Error::Unavailable)?, &mut self.origin, act, &outcome)?;
        if outcome.accepted && capability == "intent.request" {
            if !self.requests.contains_key(&request) && self.requests.len() >= MAX_ITEMS as usize {
                return Err(Error::Full);
            }
            self.requests.entry(request).or_insert(Stage::Admitted);
        } else if outcome.accepted && capability == "intent.cancel" {
            self.requests.remove(&request);
        }
        Ok(())
    }

    fn original_for_execution(&self, request: &str) -> Result<Value> {
        #[cfg(feature = "browser-installed-host")]
        if self.remote.is_some() { return self.remote_original(request); }
        administrator_stored_action(self.store.as_ref().ok_or(Error::Unavailable)?,
            &self.origin_witness.target, &self.executor_witness.target, request)
    }

    fn fence_cancel(&mut self, action: &Value, request: &str) -> Result<()> {
        // Authenticate the original request/owner and exact tuple before the
        // stricter runtime publication fence. Store still validates cancel epoch,
        // deadline and current Authority in the ordinary action transaction.
        let original = self
            .store.as_mut().ok_or(Error::Unavailable)?
            .work_adapter_action(&self.origin_witness.target, request)?
            .ok_or(Error::Denied)?;
        if !original.accepted
            || original.capability != "intent.request"
            || action["coglet"] != self.origin_witness.target
        {
            return Err(Error::Denied);
        }
        let args = &original.envelope["act"]["action"]["args"];
        for field in [
            "request", "owner", "executor", "turn", "call", "epoch", "deadline",
        ] {
            if action["args"][field] != args[field] {
                return Err(Error::Denied);
            }
        }
        let service = self.executor.service();
        let mut runtime = service.lock().map_err(|_| Error::Unavailable)?;
        if runtime.browser_assignment_receipt(request).is_ok() {
            runtime
                .fence_browser_work(request)
                .map_err(|_| Error::Unavailable)?;
        }
        Ok(())
    }

    fn executor_act(&mut self, act: &Value) -> Result<()> {
        #[cfg(feature = "browser-installed-host")]
        if self.remote.is_some() { return self.remote_act(WorkRole::Executor, act); }
        if act["action"]["capability"] != "intent.complete" {
            return Err(Error::Denied);
        }
        let request = act["action"]["args"]["request"]
            .as_str()
            .ok_or(Error::Invalid)?
            .to_owned();
        let surface = self.executor.session().surface().to_owned();
        let old = self.store.as_mut().ok_or(Error::Unavailable)?.work_adapter_lookup(&surface, act)?;
        let outcome = match old {
            Some(old) => old,
            None => {
                let service = self.executor.service();
                let runtime = service.lock().map_err(|_| Error::Unavailable)?;
                if act["action"]["args"]["status"] == "succeeded" {
                    let clock = sample(&runtime)?;
                    let evidence = runtime
                        .browser_joined_evidence(
                            &self.registration,
                            &request,
                            clock.work.logical_us.ok_or(Error::DeadlineExceeded)?,
                        )
                        .map_err(|_| Error::Denied)?;
                    self.store.as_mut().ok_or(Error::Unavailable)?.work_browser_retain_joined(
                        WorkRole::Executor,
                        &self.executor_witness,
                        &evidence,
                        &clock.work,
                    )?;
                    self.store.as_mut().ok_or(Error::Unavailable)?.work_browser_retain_joined(
                        WorkRole::Origin,
                        &self.origin_witness,
                        &evidence,
                        &clock.work,
                    )?;
                }
                self.store.as_mut().ok_or(Error::Unavailable)?.work_browser_adapter_complete(
                    &surface,
                    &self.executor_witness,
                    act,
                    || {
                        let clock = sample(&runtime)?;
                        let ready = runtime
                            .browser_work_readiness(
                                &self.registration,
                                self.executor.session(),
                                self.browser.session(),
                                &request,
                                clock.work.logical_us.ok_or(Error::DeadlineExceeded)?,
                            )
                            .map_err(|_| Error::Denied)?;
                        Ok((clock, ready))
                    },
                )?
            }
        };
        Self::answer(self.store.as_mut().ok_or(Error::Unavailable)?, &mut self.executor, act, &outcome)?;
        if outcome.accepted {
            if !self.requests.contains_key(&request) && self.requests.len() >= MAX_ITEMS as usize {
                return Err(Error::Full);
            }
            self.requests.insert(request, Stage::Complete);
        }
        Ok(())
    }

    fn answer(
        store: &mut Store,
        session: &mut BrowserRouterSession,
        act: &Value,
        outcome: &crate::work_router::ActOutcome,
    ) -> Result<()> {
        send(session, json!({"type":"accept","body":outcome.receipt}))?;
        if !outcome.accepted {
            return Ok(());
        }
        let id = act["action"]["id"].as_str().ok_or(Error::Invalid)?;
        let correlation = act["action"]["correlation_id"]
            .as_str()
            .ok_or(Error::Invalid)?;
        let surface = session.session().surface().to_owned();
        let Some(seq) = store.work_adapter_outcome_reserve(&surface, id)? else {
            return Ok(());
        };
        let clock = now(session)?.adapter_us.ok_or(Error::DeadlineExceeded)?;
        // This is the ordinary adapter's empty admission outcome, not a browser
        // execution result. Actual browser success requires joined open AND keep.
        send(
            session,
            json!({"type":"event","body":{"source":surface,
            "kind":"action.outcome","seq":seq,"logical_time":clock,"correlation_id":correlation,
            "payload":{"id":id,"correlation_id":correlation,"status":"succeeded","result":{}}}}),
        )?;
        store.work_adapter_outcome_delivered(&surface, id)?;
        Ok(())
    }

    fn advance(&mut self, request: &str, stage: Stage) -> Result<()> {
        #[cfg(feature = "browser-installed-host")]
        if self.remote.is_some() { return self.remote_advance(request, stage); }
        // One lock order across provider/effect/report owners: origin, executor,
        // then the Store writer. No runtime lock is acquired after Store entry.
        let os = self.origin.service();
        let mut origin = os.lock().map_err(|_| Error::Unavailable)?;
        let es = self.executor.service();
        let mut runtime = es.lock().map_err(|_| Error::Unavailable)?;
        origin
            .check_browser_origin_work(
                self.origin.session(),
                request,
                sample(&origin)?
                    .work
                    .logical_us
                    .ok_or(Error::DeadlineExceeded)?,
            )
            .map_err(|_| Error::Denied)?;
        match stage {
            Stage::Admitted => {
                self.store.as_mut().ok_or(Error::Unavailable)?.work_browser_local_admit(
                    &self.origin_witness,
                    request,
                    &sample(&runtime)?.work,
                )?;
                self.store.as_mut().ok_or(Error::Unavailable)?.work_browser_assign_for(
                    &self.executor_witness,
                    request,
                    true,
                    || {
                        let clock = sample(&runtime)?.work;
                        let ready = runtime
                            .browser_execution_readiness(
                                &self.registration,
                                self.executor.session(),
                                self.browser.session(),
                                clock.logical_us.ok_or(Error::DeadlineExceeded)?,
                            )
                            .map_err(|_| Error::Denied)?;
                        Ok((clock, ready))
                    },
                )?;
                self.requests
                    .insert(request.to_owned(), Stage::AwaitingApproval);
            }
            Stage::Approved | Stage::AwaitingApproval => {
                // Runtime receipt reconciliation precedes any new event delivery.
                // The Store receiver owns the event, sequence and acknowledgement.
                self.store.as_mut().ok_or(Error::Unavailable)?.work_browser_deliver_assignment_current(
                    &self.executor_witness,
                    request,
                    &self.registration,
                    &mut runtime,
                    self.executor.session(),
                    self.browser.session(),
                    |runtime| sample(runtime).unwrap_or_default(),
                )?;
                self.requests.insert(request.to_owned(), Stage::Received);
            }
            Stage::Complete => {
                let observe = || {
                    let clock = sample(&runtime)?.work;
                    let ready = runtime
                        .browser_work_readiness(
                            &self.registration,
                            self.executor.session(),
                            self.browser.session(),
                            request,
                            clock.logical_us.ok_or(Error::DeadlineExceeded)?,
                        )
                        .map_err(|_| Error::Denied)?;
                    Ok((clock, ready))
                };
                if !self
                    .store.as_mut().ok_or(Error::Unavailable)?
                    .work_browser_local_report(&self.origin_witness, request, observe)?
                {
                    self.requests.remove(request);
                    return Ok(());
                }
                self.store.as_mut().ok_or(Error::Unavailable)?.work_browser_take_report(
                    &self.origin_witness,
                    request,
                    true,
                    &sample(&runtime)?.work,
                    observe,
                )?;
                self.store.as_mut().ok_or(Error::Unavailable)?.work_browser_deliver_report_current(
                    &self.origin_witness,
                    request,
                    &runtime,
                    &self.registration,
                    self.executor.session(),
                    self.browser.session(),
                    &mut origin,
                    self.origin.session(),
                    || sample(&runtime).unwrap_or_default(),
                    |origin| {
                        sample(origin)?
                            .work
                            .logical_us
                            .ok_or(Error::DeadlineExceeded)
                    },
                )?;
                self.requests.insert(request.to_owned(), Stage::Returned);
            }
            Stage::Received | Stage::Returned => (),
            #[cfg(feature = "browser-provider-native")]
            Stage::Refused => (),
        }
        Ok(())
    }
}
