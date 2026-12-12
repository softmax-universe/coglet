//! Original receiver-side browser owner. The authenticated remote Store owns
//! Work provenance. Current operation and disclosure permission stay on Mini.
use super::*;
use coglet_proto::transport::Session;
use coglet_runtime::{InstalledBrowserPublication, browser_work::BrowserBinding};
use std::collections::BTreeSet;
use std::task::{Context, Poll};

pub(super) struct Remote {
    session: Session,
    binding: [u8; 32],
    lifetime: String,
    pub(super) handler: DeviceHandler,
    pub(super) owner: String,
    pub(super) executor: String,
    originals: BTreeMap<String, Value>,
    deliveries: BTreeMap<String, Value>,
    assignments: BTreeSet<String>,
    returns: BTreeSet<String>,
}
impl Remote {
    pub(super) fn live(&self) -> std::result::Result<(), String> {
        if self.session.channel_binding().ok() != Some(self.binding) {
            return Err("unavailable: original hub session lost".into());
        }
        Ok(())
    }

    pub(super) fn check_link(&self) -> Result<()> {
        self.live().map_err(|_| Error::Unavailable)
    }

    pub(super) fn check_assignment(&self, request: &str) -> Result<()> {
        self.check_link()?;
        if self.assignments.contains(request) { Ok(()) } else { Err(Error::Denied) }
    }

    pub(super) fn authorize<T>(&self, apply: impl FnOnce() -> coglet_runtime::Result<T>) -> Result<T> {
        self.handler.with_browser_receiver_authority(&self.owner, &self.executor, |current| {
            current()?;
            self.live()?;
            apply()
        }).map_err(|_| Error::Denied)
    }

    async fn exchange(&self, id: &str, target: &str, operation: &str, body: Value) -> Result<Value> {
        self.check_link()?;
        let reply = self.session.request(json!({"method":"hub.browser_work","target":target,
            "correlation_id":id,"timeout_ms":500,"params":{"operation":operation,"body":body}}))
            .await.map_err(|_| Error::Unavailable)?;
        self.check_link()?;
        if reply["type"] != "reply" || reply["correlation_id"] != id { return Err(Error::Denied); }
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
        handler: &DeviceHandler, session: Session, binding: &BrowserBinding,
        origin_witness: Witness, executor_witness: Witness, mut browser: BrowserWorkAdapterSession,
        lifetime: Duration,
    ) -> Result<Self> {
        if !binding.valid() || lifetime.is_zero() || lifetime > Duration::from_secs(30)
            || origin_witness.target == executor_witness.target
            || executor_witness.target != binding.browser_executor
            || session.peer() != origin_witness.hub || session.peer() != executor_witness.hub
            || session.local() != origin_witness.device || session.local() != executor_witness.device
            || browser.session().surface() != binding.browser_adapter
        { return Err(Error::Denied); }
        let until = Instant::now() + lifetime;
        let (origin_target, executor_target) = (origin_witness.target.clone(), executor_witness.target.clone());
        let prepare = async move {
            use coglet_runtime::browser_work::BrowserRouterRole;
            handler.verify_browser_clock_origin(&origin_target, binding).await
                .map_err(|_| Error::Denied)?;
            let registration = handler.authenticate_browser_registration(binding).await
                .map_err(|_| Error::Denied)?;
            let origin = handler.attach_browser_work_router(&origin_target, binding, BrowserRouterRole::Origin).await
                .map_err(|_| Error::Denied)?;
            let executor = handler.attach_browser_work_router(&executor_target, binding, BrowserRouterRole::Executor).await
                .map_err(|_| Error::Denied)?;
            Ok::<_, Error>((registration, origin, executor))
        };
        tokio::pin!(prepare);
        let (registration, mut origin, mut executor) = loop {
            tokio::select! {
                result = &mut prepare => break result?,
                _ = tokio::time::sleep(Duration::from_millis(10)) => {
                    if Instant::now() >= until { return Err(Error::DeadlineExceeded); }
                    let _ = browser.poll_receive().map_err(|_| Error::Unavailable)?;
                    let _ = browser.poll_control().map_err(|_| Error::Unavailable)?;
                }
            }
        };
        let es = executor.service();
        if !browser.session().belongs_to_service(&es) || origin.session().surface() == executor.session().surface() {
            return Err(Error::Denied);
        }
        let remote = Remote {
            binding: session.channel_binding().map_err(|_| Error::Unavailable)?, session,
            lifetime: correlation(), handler: handler.clone(), owner: origin_witness.target.clone(),
            executor: executor_witness.target.clone(), originals: BTreeMap::new(), deliveries: BTreeMap::new(),
            assignments: BTreeSet::new(), returns: BTreeSet::new(),
        };
        let start = now(&origin)?.adapter_us.ok_or(Error::DeadlineExceeded)?;
        let reply = remote.exchange(&remote.lifetime, &remote.owner, "open", json!({
            "clock":start, "binding":binding, "sources":[origin.session().surface(),executor.session().surface()],
            "registration":{"revision":registration.revision(),"code_generation":registration.code_generation(),
                "delegation_generation":registration.delegation_generation(),"router":registration.router(),"device":registration.device()}
        })).await?;
        for (index, target, witness, role) in [(0,&mut origin,&origin_witness,WorkRole::Origin),
            (1,&mut executor,&executor_witness,WorkRole::Executor)] {
            let epoch = reply["epochs"][index].as_u64().filter(|e| *e > target.session().grant_epoch()).ok_or(Error::Denied)?;
            let start_now = now(target)?.adapter_us.ok_or(Error::DeadlineExceeded)?;
            negotiate_at(target, witness, role, epoch, start_now, start.checked_add(30_000_000).ok_or(Error::Full)?)?;
        }
        {
            let mut runtime = es.lock().map_err(|_| Error::Unavailable)?;
            runtime.install_browser_work_boundary(&registration).map_err(|_| Error::Denied)?;
            runtime.browser_execution_readiness(&registration, executor.session(), browser.session(),
                sample(&runtime)?.work.logical_us.ok_or(Error::DeadlineExceeded)?).map_err(|_| Error::Denied)?;
        }
        Ok(Self { store: None, remote: Some(remote), origin,executor,browser,registration,
            origin_witness,executor_witness,requests:BTreeMap::new(), dispatch:None,until,retired:false,
            boundary:"opened_remote",phase:Phase::OriginWake })
    }

    pub(super) fn remote_original(&self, request: &str) -> Result<Value> {
        let remote = self.remote.as_ref().ok_or(Error::Unavailable)?;
        remote.check_link()?;
        if self.retired || Instant::now() >= self.until || !self.requests.contains_key(request) {
            return Err(Error::Denied);
        }
        self.origin.check_current().map_err(|_| Error::Denied)?;
        self.executor.check_current().map_err(|_| Error::Denied)?;
        let os = self.origin.service();
        let origin = os.lock().map_err(|_| Error::Unavailable)?;
        origin.check_browser_origin_work(self.origin.session(),request,
            sample(&origin)?.work.logical_us.ok_or(Error::DeadlineExceeded)?).map_err(|_| Error::Denied)?;
        remote.originals.get(request).cloned().ok_or(Error::Denied)
    }

    pub(super) fn remote_act(&mut self, role: WorkRole, act: &Value) -> Result<()> {
        let remote = self.remote.as_mut().ok_or(Error::Unavailable)?;
        let action = &act["action"];
        let req = &action["args"];
        let request = req["request"].as_str().ok_or(Error::Invalid)?;
        let operation = action["capability"].as_str().ok_or(Error::Invalid)?;
        let mut body = json!({"act":act});
        let role_session = match (role, operation) {
            (WorkRole::Origin, "intent.request") if req["kind"] == "do" && req["app"] == "browser"
                && req["executor"] == remote.executor && remote.originals.len() < 128 => &mut self.origin,
            (WorkRole::Origin, "intent.cancel") => {
                let original = remote.originals.get(request).ok_or(Error::Denied)?;
                for field in ["request","owner","executor","turn","call","epoch","deadline"] {
                    if req[field] != original["args"][field] { return Err(Error::Denied); }
                }
                remote.assignments.remove(request);
                remote.returns.remove(request);
                let es = self.executor.service();
                let mut runtime = es.lock().map_err(|_| Error::Unavailable)?;
                if runtime.browser_assignment_receipt(request).is_ok() {
                    runtime.fence_browser_work(request).map_err(|_| Error::Denied)?;
                }
                &mut self.origin
            }
            (WorkRole::Executor, "intent.complete") => {
                remote.check_assignment(request)?;
                let es = self.executor.service();
                let runtime = es.lock().map_err(|_| Error::Unavailable)?;
                let time = sample(&runtime)?.work.logical_us.ok_or(Error::DeadlineExceeded)?;
                remote.authorize(|| runtime.browser_work_readiness(&self.registration,
                    self.executor.session(), self.browser.session(),request,time))?;
                body["evidence"] = if req["status"] == "succeeded" {
                    serde_json::to_value(runtime.browser_joined_evidence(&self.registration,request,time)
                        .and_then(|e| e.completion_evidence()).map_err(|_| Error::Denied)?)?
                } else { Value::Null };
                &mut self.executor
            }
            _ => return Err(Error::Denied),
        };
        let clock = now(role_session)?.adapter_us.ok_or(Error::DeadlineExceeded)?;
        let target = action["coglet"].as_str().ok_or(Error::Denied)?;
        let response = remote.submit(target, operation, body, clock)?;
        let accepted = &response["accept"];
        if accepted["id"] != action["id"] || accepted["correlation_id"] != action["correlation_id"] {
            return Err(Error::Denied);
        }
        send(role_session,json!({"type":"accept","body":accepted}))?;
        if accepted["accepted"] != true { return Ok(()); }
        let seq = response["seq"].as_u64().ok_or(Error::Denied)?;
        send(role_session,json!({"type":"event","body":{"source":role_session.session().surface(),
            "kind":"action.outcome","seq":seq,"logical_time":now(role_session)?.adapter_us,
            "correlation_id":action["correlation_id"],"payload":{"id":action["id"],
                "correlation_id":action["correlation_id"],"status":"succeeded","result":{}}}}))?;
        match operation {
            "intent.request" | "intent.complete" => {
                if !response["event"].is_object() { return Err(Error::Unavailable); }
                if operation == "intent.request" && remote.originals.insert(request.into(), action.clone()).is_some() {
                    return Err(Error::Denied);
                }
                if remote.deliveries.insert(request.into(), response["event"].clone()).is_some() { return Err(Error::Denied); }
                let stage = if role == WorkRole::Origin {Stage::AwaitingApproval} else {Stage::Complete};
                self.requests.insert(request.into(),stage);
            }
            _ => { self.requests.remove(request); remote.deliveries.remove(request); }
        }
        Ok(())
    }

    pub(super) fn remote_advance(&mut self, request: &str, stage: Stage) -> Result<()> {
        self.remote_original(request)?;
        let remote = self.remote.as_mut().ok_or(Error::Unavailable)?;
        let event = remote.deliveries.remove(request).ok_or(Error::Denied)?;
        let report = matches!(stage, Stage::Complete);
        let (target, operation, receipt, clock) = {
            let os = self.origin.service();
            let mut origin = os.lock().map_err(|_| Error::Unavailable)?;
            let es = self.executor.service();
            let mut executor = es.lock().map_err(|_| Error::Unavailable)?;
            let origin_now = sample(&origin)?.work.logical_us.ok_or(Error::DeadlineExceeded)?;
            let executor_now = sample(&executor)?.work.logical_us.ok_or(Error::DeadlineExceeded)?;
            let original = &remote.originals[request];
            if event["correlation_id"] != original["correlation_id"] { return Err(Error::Denied); }
            origin.check_browser_origin_work(self.origin.session(),request,origin_now).map_err(|_| Error::Denied)?;
            if report {
                if !remote.assignments.contains(request) || event["kind"] != "intent.report" { return Err(Error::Denied); }
                let receipt = remote.authorize(|| {
                    executor.browser_work_readiness(&self.registration,self.executor.session(),self.browser.session(),request,executor_now)?;
                    origin.admit_browser_report(self.origin.session(), &event, origin_now)
                })?;
                (&remote.owner, "intent.report.ack", serde_json::to_value(receipt)?, origin_now)
            } else {
                if !matches!(stage, Stage::Approved) || event["kind"] != "intent.assign"
                    || event["payload"] != original["args"] { return Err(Error::Denied); }
                remote.authorize(|| executor.admit_browser_work(&self.registration,self.executor.session(),
                    self.browser.session(),&event,executor_now))?;
                let receipt = executor.browser_assignment_receipt(request).map_err(|_| Error::Denied)?;
                (&remote.executor,"intent.assign.ack",serde_json::to_value(receipt)?,executor_now)
            }
        };
        let digest = coglet_runtime::digest(&coglet_runtime::cbor(&receipt).map_err(|_| Error::Invalid)?);
        let response = remote.submit(target, operation, json!({"receipt":receipt}),clock)?;
        if response["ack"] != digest { return Err(Error::Denied); }
        if report { remote.returns.insert(request.into()); } else { remote.assignments.insert(request.into()); }
        self.requests.insert(request.into(), if report { Stage::Returned } else { Stage::Received });
        Ok(())
    }

    pub(super) fn remote_provider(
        &mut self, publication: &mut InstalledBrowserPublication<'_>, cx: &mut Context<'_>,
    ) -> Result<Poll<std::io::Result<bool>>> {
        let remote = self.remote.as_ref().ok_or(Error::Unavailable)?;
        if self.retired || Instant::now() >= self.until || remote.check_link().is_err() {
            publication.abort();
            return Err(Error::Unavailable);
        }
        publication.poll_with_store_boundary(cx, |native| {
            let original = native.request()?;
            let request = original["request"].as_str().ok_or("permission_denied")?;
            if !remote.returns.contains(request) || remote.originals[request]["args"] != original
                || native.owner() != remote.owner || native.executor() != remote.executor
                || native.binding() != self.registration.binding() { return Err("permission_denied".into()); }
            remote.handler.with_browser_receiver_authority(&remote.owner, &remote.executor, |current| {
                native.poll(&|_, _, _| current().and_then(|_| remote.live()))
            })
        }).map_err(|_| Error::Denied)
    }
}
