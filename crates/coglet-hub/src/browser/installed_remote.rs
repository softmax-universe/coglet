//! Original receiver-side browser owner. The authenticated remote Store owns
//! Work provenance. Current operation and disclosure permission stay on Mini.
use super::*;
use coglet_proto::transport::{BrowserPollKey, Session};
use coglet_runtime::browser_work::{
    BrowserBinding, BrowserDispatchAttempt, BrowserDispatchWritePermit,
};
use coglet_runtime::{SurfaceSession, socket::BrowserWorkSocketWriter};
use std::collections::BTreeSet;

pub(super) struct Remote {
    session: Session,
    binding: [u8; 32],
    lifetime: String,
    handler: DeviceHandler,
    owner: String,
    executor: String,
    originals: BTreeMap<String, Value>,
    deliveries: BTreeMap<String, Value>,
    assignments: BTreeSet<String>,
    pub(super) refusals: BTreeSet<String>,
    ordinals: BTreeMap<(String, String, String), u32>,
}
impl Remote {
    pub(super) fn check_link(&self) -> Result<()> {
        if self.session.channel_binding().ok() == Some(self.binding) {
            Ok(())
        } else {
            Err(Error::Unavailable)
        }
    }
    fn authorize<T>(&self, apply: impl FnOnce() -> coglet_runtime::Result<T>) -> Result<T> {
        self.handler
            .with_browser_receiver_authority(&self.owner, &self.executor, |current| {
                current()?;
                self.check_link().map_err(|e| e.to_string())?;
                apply()
            })
            .map_err(|_| Error::Denied)
    }

    #[cfg(feature = "browser-provider-native")]
    pub(super) fn provision_disclosure(
        &self,
        runtime: &mut RuntimeService,
        origin: &BrowserRouterSession,
        original: &Value,
        request: &str,
        destination: &coglet_runtime::browser_work::BrowserProviderDestination,
    ) -> Result<()> {
        if runtime
            .original_browser_provider_destination(original)
            .map_err(|_| Error::Denied)?
            != destination
        {
            return Err(Error::Denied);
        }
        self.authorize(|| {
            let time = runtime.supervised_clock_mapping()?.0;
            runtime.check_browser_origin_work(origin.session(), request, time)?;
            runtime.provision_browser_provider_disclosure(request, destination, time)
        })
    }

    pub(super) fn provision_execution(
        &self,
        origin: &RuntimeService,
        session: &BrowserRouterSession,
        action: &Value,
        request: &str,
        provision: impl FnOnce() -> coglet_runtime::Result<()>,
    ) -> Result<()> {
        origin
            .original_browser_provider_destination(action)
            .map_err(|_| Error::Denied)?;
        self.authorize(|| {
            let time = origin.supervised_clock_mapping()?.0;
            origin.check_browser_origin_work(session.session(), request, time)?;
            provision()
        })
    }
    pub(super) fn original_action(&self, request: &str) -> Result<Value> {
        self.originals.get(request).cloned().ok_or(Error::Denied)
    }

    pub(super) fn effect_eligible(&self, origin: &RuntimeService, request: &str) -> Result<bool> {
        if self.refusals.contains(request) {
            return Ok(true);
        }
        Ok(origin
            .check_original_browser_disclosure(
                &self.original_action(request)?,
                origin
                    .supervised_clock_mapping()
                    .map_err(|_| Error::Denied)?
                    .0,
            )
            .is_ok())
    }

    pub(super) fn prepare_effect(
        &self,
        router: &BrowserInstalledRouter,
        runtime: &mut RuntimeService,
        request: &str,
        action: &str,
    ) -> Result<Option<BrowserDispatchAttempt>> {
        if !self.assignments.contains(request) {
            return Err(Error::Denied);
        }
        self.authorize(|| {
            let time = runtime.supervised_clock_mapping()?.0;
            let (registration, executor, browser) = (
                &router.registration,
                router.executor.session(),
                router.browser.session(),
            );
            if self.refusals.contains(request) {
                runtime.refuse_browser_work_dispatch(
                    registration,
                    executor,
                    browser,
                    request,
                    action,
                    time,
                )?;
                return Ok(None);
            }
            runtime
                .prepare_browser_work_dispatch(
                    registration,
                    executor,
                    browser,
                    request,
                    action,
                    time,
                )
                .map(Some)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn poll_effect(
        &mut self,
        request: &str,
        origin: &RuntimeService,
        runtime: &RuntimeService,
        registration: &BrowserRegistration,
        executor: &BrowserRouterSession,
        browser: &SurfaceSession,
        attempt: &mut BrowserDispatchAttempt,
        writer: &mut BrowserWorkSocketWriter<'_>,
        permit: &BrowserDispatchWritePermit<'_>,
        until: Instant,
    ) -> Result<std::task::Poll<std::io::Result<bool>>> {
        let original = runtime
            .browser_work_request(request)
            .map_err(|_| Error::Denied)?;
        let cursor = attempt.action().to_owned();
        let action = self.original_action(request)?;
        let remote_clock = self.handler.browser_poll_clock();
        let clocks = || -> coglet_runtime::Result<_> {
            Ok((
                remote_clock(),
                origin.supervised_clock_mapping()?.0,
                runtime.supervised_clock_mapping()?.0,
            ))
        };
        let initial = clocks().map_err(|_| Error::Denied)?;
        runtime
            .browser_work_readiness(
                registration,
                executor.session(),
                browser,
                request,
                initial.2,
            )
            .map_err(|_| Error::Denied)?;
        origin
            .check_original_browser_disclosure(&action, initial.1)
            .map_err(|_| Error::Denied)?;
        self.poll("effect", &cursor, &original, until, initial, |check| {
            runtime.poll_browser_work_dispatch(
                registration,
                executor.session(),
                browser,
                attempt,
                runtime.supervised_clock_mapping()?.0,
                |bytes| {
                    writer.poll_write(permit, bytes, &mut || {
                        let (unix, o, e) = clocks().map_err(std::io::Error::other)?;
                        origin
                            .check_original_browser_disclosure(&action, o)
                            .map_err(std::io::Error::other)?;
                        check(unix, o, e).map_err(std::io::Error::other)
                    })
                },
            )
        })
        .map_err(|_| Error::Unavailable)
    }

    /// Face's fixed deadline-elapsed unknown-effect failure. It discloses nothing
    /// private and no assign/report ACK or live disclosure can exist at expiry, so
    /// there is no remote poll hold; receiver authority, kill and the link still
    /// gate EVERY physical write.
    pub(super) fn poll_deadline_failure(
        &self,
        until: std::time::Instant,
        apply: impl FnOnce(
            &dyn Fn(Option<u64>, u64, u64) -> coglet_runtime::Result<()>,
        ) -> coglet_runtime::Result<std::task::Poll<std::io::Result<bool>>>,
    ) -> coglet_runtime::Result<std::task::Poll<std::io::Result<bool>>> {
        self.handler
            .with_browser_receiver_authority(&self.owner, &self.executor, |authority| {
                apply(&|_, _, _| {
                    authority()?;
                    self.check_link().map_err(|e| e.to_string())?;
                    if std::time::Instant::now() >= until {
                        return Err("unavailable".into());
                    }
                    Ok(())
                })
            })
    }

    pub(super) fn poll(
        &mut self,
        kind: &str,
        cursor: &str,
        original: &Value,
        until: Instant,
        initial: (Option<u64>, u64, u64),
        apply: impl FnOnce(
            &dyn Fn(Option<u64>, u64, u64) -> coglet_runtime::Result<()>,
        ) -> coglet_runtime::Result<std::task::Poll<std::io::Result<bool>>>,
    ) -> coglet_runtime::Result<std::task::Poll<std::io::Result<bool>>> {
        use std::task::Poll;
        self.check_link().map_err(|e| e.to_string())?;
        let (unix, origin, executor) = initial;
        if origin.max(executor) == 0 || unix.is_none() || Instant::now() >= until {
            return Err("deadline_exceeded".into());
        }
        let request = original["request"].as_str().ok_or("permission_denied")?;
        let local = self.originals.get(request).ok_or("permission_denied")?;
        if &local["args"] != original || !self.assignments.contains(request) {
            return Err("permission_denied".into());
        }
        let ordinal = self
            .ordinals
            .entry((request.into(), kind.into(), cursor.into()))
            .or_default();
        *ordinal = ordinal
            .checked_add(1)
            .filter(|n| *n <= 4096)
            .ok_or("permission_denied")?;
        let key = json!(BrowserPollKey {
            request: request.into(),
            kind: kind.into(),
            cursor: cursor.into(),
            ordinal: *ordinal
        });
        let digest = |v: &Value| coglet_runtime::cbor(v).map(|b| coglet_runtime::digest(&b));
        let token = digest(&json!([hex::encode(self.binding), self.lifetime, key]))?;
        let origin_anchor = Instant::now();
        let request_digest = digest(original)?;
        self.handler.browser_receiver_poll_boundary(&self.owner, &self.executor, Some(&token), |authority| {
            let response = self.submit(&self.owner, "poll.begin",
                json!({"poll":key,"digest":request_digest}), origin.max(executor)).map_err(|e| e.to_string())?;
            if response["refused"] == key {
                self.handler.resolve_browser_receiver_poll(&token)?;
                return Err("permission_denied".into());
            }
            if response["poll"] != key { return Err("permission_denied".into()); }
            let floor = response["unix"].as_u64().ok_or("permission_denied")?;
            let expiry = response["expires"].as_u64().ok_or("permission_denied")?;
            let start = response["clock"].as_u64().ok_or("permission_denied")?;
            let deadline = response["deadline"].as_u64().ok_or("permission_denied")?;
            let observed = std::cell::Cell::new(initial);
            let check = |current, o, e| {
                authority()?;
                self.check_link().map_err(|e| e.to_string())?;
                let fresh = (self.handler.browser_poll_clock())();
                let (old, last_o, last_e) = observed.get();
                if !matches!(fresh, Some(t) if fresh >= current && current >= unix && current >= old && t >= floor && t < expiry)
                    || Instant::now() >= until || o < last_o || e < last_e || o >= deadline || e >= deadline
                    || u64::try_from(origin_anchor.elapsed().as_micros()).ok()
                        .and_then(|delta| start.checked_add(delta)).is_none_or(|time| time >= deadline)
                {
                    return Err("deadline_exceeded".into());
                }
                observed.set((fresh,o,e));
                Ok(())
            };
            // A returned refusal or I/O error ends this cursor. An uncertain
            // begin/resolve reply leaves Mini fenced.
            let result = apply(&check);
            let progress = match &result {
                Ok(Poll::Ready(Ok(true))) => "complete",
                Err(_) | Ok(Poll::Ready(Err(_))) => "failed",
                _ => "pending",
            };
            let response = self.submit(&self.owner, "poll.resolve", json!({"poll":key,"progress":progress}),
                observed.get().1.max(observed.get().2)).map_err(|e| e.to_string())?;
            if response["resolved"] != key { return Err("permission_denied".into()); }
            self.handler.resolve_browser_receiver_poll(&token)?;
            result
        })
    }

    async fn exchange(
        &self,
        id: &str,
        target: &str,
        operation: &str,
        body: Value,
    ) -> Result<Value> {
        self.check_link()?;
        let reply = self
            .session
            .request(json!({"method":"hub.browser_work","target":target,
            "correlation_id":id,"timeout_ms":500,"params":{"operation":operation,"body":body}}))
            .await
            .map_err(|_| Error::Unavailable)?;
        if reply["type"] != "reply" || reply["correlation_id"] != id {
            return Err(Error::Denied);
        }
        Ok(reply["result"].clone())
    }
    fn submit(&self, target: &str, operation: &str, mut body: Value, clock: u64) -> Result<Value> {
        body["owner_lifetime"] = json!(self.lifetime);
        body["clock"] = json!(clock);
        let id = correlation();
        tokio::runtime::Handle::current().block_on(self.exchange(&id, target, operation, body))
    }
}
fn correlation() -> String {
    hex::encode(&iroh::SecretKey::generate().to_bytes()[..16])
}

impl BrowserInstalledRouter {
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn open_remote(
        handler: &DeviceHandler,
        session: Session,
        binding: &BrowserBinding,
        origin_witness: Witness,
        executor_witness: Witness,
        mut browser: BrowserWorkAdapterSession,
        lifetime: Duration,
    ) -> Result<Self> {
        if session.peer() != origin_witness.hub
            || session.peer() != executor_witness.hub
            || session.local() != origin_witness.device
            || session.local() != executor_witness.device
            || [&origin_witness, &executor_witness].into_iter().any(|w| {
                handler
                    .config()
                    .targets
                    .get(&w.target)
                    .map(|p| p.delegation_generation)
                    != Some(w.delegation_generation)
            })
        {
            return Err(Error::Denied);
        }
        let (registration, mut origin, mut executor, until) =
            crate::browser_installed_owner::attach_intent_owners(
                handler,
                binding,
                &mut browser,
                &origin_witness,
                &executor_witness,
                lifetime,
            )
            .await?;
        let es = executor.service();
        let remote = Remote {
            binding: session.channel_binding().map_err(|_| Error::Unavailable)?,
            session,
            lifetime: correlation(),
            handler: handler.clone(),
            owner: origin_witness.target.clone(),
            executor: executor_witness.target.clone(),
            originals: BTreeMap::new(),
            deliveries: BTreeMap::new(),
            assignments: BTreeSet::new(),
            refusals: BTreeSet::new(),
            ordinals: BTreeMap::new(),
        };
        let start = now(&origin)?.adapter_us.ok_or(Error::DeadlineExceeded)?;
        let reply = remote.exchange(&remote.lifetime, &remote.owner, "open", json!({
            "clock":start, "binding":binding, "sources":[origin.session().surface(),executor.session().surface()],
            "registration":{"revision":registration.revision(),"code_generation":registration.code_generation(),
                "delegation_generation":registration.delegation_generation(),"router":registration.router(),"device":registration.device()}
        })).await?;
        for (index, target, witness, role) in [
            (0, &mut origin, &origin_witness, WorkRole::Origin),
            (1, &mut executor, &executor_witness, WorkRole::Executor),
        ] {
            let epoch = reply["epochs"][index]
                .as_u64()
                .filter(|e| *e > target.session().grant_epoch())
                .ok_or(Error::Denied)?;
            let start_now = now(target)?.adapter_us.ok_or(Error::DeadlineExceeded)?;
            negotiate_at(
                target,
                witness,
                role,
                epoch,
                start_now,
                start
                    .checked_add(crate::browser::LEASE_US)
                    .ok_or(Error::Full)?,
            )?;
        }
        {
            let mut runtime = es.lock().map_err(|_| Error::Unavailable)?;
            runtime
                .install_browser_work_boundary(&registration)
                .map_err(|_| Error::Denied)?;
            runtime
                .browser_execution_readiness(
                    &registration,
                    executor.session(),
                    browser.session(),
                    sample(&runtime)?
                        .work
                        .logical_us
                        .ok_or(Error::DeadlineExceeded)?,
                )
                .map_err(|_| Error::Denied)?;
        }
        Ok(Self {
            store: None,
            remote: Some(remote),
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
            boundary: "opened_remote",
            phase: Phase::OriginWake,
        })
    }
    /// Retirement/lease loss: fence every original's publication and any held
    /// receiver work FIRST. Unknown settlement happens on the hub when the lapsed
    /// lease is replaced; nothing here claims rollback or success.
    pub(super) fn remote_fence_all(&mut self) {
        let Some(remote) = self.remote.as_mut() else {
            return;
        };
        for request in std::mem::take(&mut remote.originals).into_keys() {
            if let Ok(mut origin) = self.origin.service().lock() {
                let _ = origin.fence_original_browser_publication(self.origin.session(), &request);
            }
            if let Ok(mut runtime) = self.executor.service().lock()
                && runtime.browser_assignment_receipt(&request).is_ok()
            {
                let _ = runtime.fence_browser_work(&request);
            }
            remote.assignments.remove(&request);
            remote.deliveries.remove(&request);
        }
    }
    pub(super) fn remote_original(&self, request: &str) -> Result<Value> {
        let remote = self.remote.as_ref().ok_or(Error::Unavailable)?;
        remote.check_link()?;
        remote.original_action(request)
    }

    pub(super) fn remote_act(&mut self, role: WorkRole, act: &Value) -> Result<()> {
        let remote = self.remote.as_mut().ok_or(Error::Unavailable)?;
        let action = &act["action"];
        let req = &action["args"];
        let request = req["request"].as_str().ok_or(Error::Invalid)?;
        let operation = action["capability"].as_str().ok_or(Error::Invalid)?;
        let mut body = json!({"act":act});
        let role_session = match (role, operation) {
            (WorkRole::Origin, "intent.request")
                if req["kind"] == "do"
                    && req["app"] == "browser"
                    && req["executor"] == remote.executor
                    && remote.originals.len() < 128 =>
            {
                &mut self.origin
            }
            (WorkRole::Origin, "intent.cancel") => {
                let original = remote.originals.get(request).ok_or(Error::Denied)?;
                for field in [
                    "request", "owner", "executor", "turn", "call", "epoch", "deadline",
                ] {
                    if req[field] != original["args"][field] {
                        return Err(Error::Denied);
                    }
                }
                if action["coglet"] != remote.owner {
                    return Err(Error::Denied);
                }
                self.origin
                    .service()
                    .lock()
                    .map_err(|_| Error::Unavailable)?
                    .fence_original_browser_publication(self.origin.session(), request)
                    .map_err(|_| Error::Denied)?;
                let es = self.executor.service();
                let mut runtime = es.lock().map_err(|_| Error::Unavailable)?;
                if runtime.browser_assignment_receipt(request).is_ok() {
                    runtime
                        .fence_browser_work(request)
                        .map_err(|_| Error::Denied)?;
                }
                remote.assignments.remove(request);
                &mut self.origin
            }
            (WorkRole::Executor, "intent.complete") => {
                if !remote.assignments.contains(request) {
                    return Err(Error::Denied);
                }
                let es = self.executor.service();
                let runtime = es.lock().map_err(|_| Error::Unavailable)?;
                let time = sample(&runtime)?
                    .work
                    .logical_us
                    .ok_or(Error::DeadlineExceeded)?;
                remote.authorize(|| {
                    runtime.browser_work_readiness(
                        &self.registration,
                        self.executor.session(),
                        self.browser.session(),
                        request,
                        time,
                    )
                })?;
                body["evidence"] = if req["status"] == "succeeded" {
                    serde_json::to_value(
                        runtime
                            .browser_joined_evidence(&self.registration, request, time)
                            .and_then(|e| e.completion_evidence())
                            .map_err(|_| Error::Denied)?,
                    )?
                } else {
                    Value::Null
                };
                &mut self.executor
            }
            _ => return Err(Error::Denied),
        };
        let clock = now(role_session)?
            .adapter_us
            .ok_or(Error::DeadlineExceeded)?;
        let target = action["coglet"].as_str().ok_or(Error::Denied)?;
        let response = remote.submit(target, operation, body, clock)?;
        let accepted = &response["accept"];
        if accepted["id"] != action["id"] || accepted["correlation_id"] != action["correlation_id"]
        {
            return Err(Error::Denied);
        }
        send(role_session, json!({"type":"accept","body":accepted}))?;
        if accepted["accepted"] != true {
            return Ok(());
        }
        let seq = response["seq"].as_u64().ok_or(Error::Denied)?;
        send(
            role_session,
            json!({"type":"event","body":{"source":role_session.session().surface(),
            "kind":"action.outcome","seq":seq,"logical_time":now(role_session)?.adapter_us,
            "correlation_id":action["correlation_id"],"payload":{"id":action["id"],
                "correlation_id":action["correlation_id"],"status":"succeeded","result":{}}}}),
        )?;
        match operation {
            "intent.request" | "intent.complete" => {
                if !response["event"].is_object() {
                    return Err(Error::Unavailable);
                }
                if operation == "intent.request"
                    && remote
                        .originals
                        .insert(request.into(), action.clone())
                        .is_some()
                {
                    return Err(Error::Denied);
                }
                if remote
                    .deliveries
                    .insert(request.into(), response["event"].clone())
                    .is_some()
                {
                    return Err(Error::Denied);
                }
                let stage = if role == WorkRole::Origin {
                    Stage::AwaitingApproval
                } else {
                    Stage::Complete
                };
                self.requests.insert(request.into(), stage);
            }
            _ => {
                self.requests.remove(request);
                remote.deliveries.remove(request);
            }
        }
        Ok(())
    }
    pub(super) fn remote_advance(&mut self, request: &str, stage: Stage) -> Result<()> {
        let remote = self.remote.as_mut().ok_or(Error::Unavailable)?;
        let event = remote.deliveries.remove(request).ok_or(Error::Denied)?;
        let report = matches!(stage, Stage::Complete);
        let (target, operation, receipt, clock) = {
            let os = self.origin.service();
            let mut origin = os.lock().map_err(|_| Error::Unavailable)?;
            let es = self.executor.service();
            let mut executor = es.lock().map_err(|_| Error::Unavailable)?;
            let origin_now = sample(&origin)?
                .work
                .logical_us
                .ok_or(Error::DeadlineExceeded)?;
            let executor_now = sample(&executor)?
                .work
                .logical_us
                .ok_or(Error::DeadlineExceeded)?;
            let original = remote.originals.get(request).ok_or(Error::Denied)?;
            if event["correlation_id"] != original["correlation_id"] {
                return Err(Error::Denied);
            }
            origin
                .check_browser_origin_work(self.origin.session(), request, origin_now)
                .map_err(|_| Error::Denied)?;
            if report {
                if !remote.assignments.contains(request) || event["kind"] != "intent.report" {
                    return Err(Error::Denied);
                }
                let receipt = remote.authorize(|| {
                    executor.browser_work_readiness(
                        &self.registration,
                        self.executor.session(),
                        self.browser.session(),
                        request,
                        executor_now,
                    )?;
                    origin.admit_browser_report(self.origin.session(), &event, origin_now)
                })?;
                (
                    &remote.owner,
                    "intent.report.ack",
                    serde_json::to_value(receipt)?,
                    origin_now,
                )
            } else {
                if !matches!(stage, Stage::Approved)
                    || event["kind"] != "intent.assign"
                    || event["payload"] != original["args"]
                {
                    return Err(Error::Denied);
                }
                remote.authorize(|| {
                    executor.admit_browser_work(
                        &self.registration,
                        self.executor.session(),
                        self.browser.session(),
                        &event,
                        executor_now,
                    )
                })?;
                let receipt = executor
                    .browser_assignment_receipt(request)
                    .map_err(|_| Error::Denied)?;
                (
                    &remote.executor,
                    "intent.assign.ack",
                    serde_json::to_value(receipt)?,
                    executor_now,
                )
            }
        };
        let digest =
            coglet_runtime::digest(&coglet_runtime::cbor(&receipt).map_err(|_| Error::Invalid)?);
        let response = remote.submit(target, operation, json!({"receipt":receipt}), clock)?;
        if response["ack"] != digest {
            return Err(Error::Denied);
        }
        if !report {
            remote.assignments.insert(request.into());
        }
        self.requests.insert(
            request.into(),
            if report {
                Stage::Returned
            } else {
                Stage::Received
            },
        );
        Ok(())
    }
}
