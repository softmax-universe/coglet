//! Once-only durable ordinary Work ingress, not guest/effect/provider permission.
//! The Store owner retains current request-specific Authority across this call.
use super::*;
#[cfg(feature = "device")]
use coglet_proto::peering::PeeringSession;
use coglet_types::work_clock::{
    ExecutionDeadline, MAX_REQUESTS, PROJECTION_PATH, RequestClock, RequestClocks,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WorkAdmission {
    pub(super) event: Value,
    origin: String,
    binding_sha256: String,
    origin_instance: String,
    executor_instance: String,
    pub(super) source_epoch: u64,
    execution: ExecutionDeadline,
    #[serde(default)]
    pub(super) fenced: bool,
    #[serde(default)]
    ask: Option<WorkAsk>,
    #[serde(default)]
    config: Option<String>,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    manifest: Option<Value>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkAsk {
    request: Value,
    timer: Value,
    wake: Option<Value>,
}
impl WorkAdmission {
    fn matches_completion(&self, action: &Value) -> bool {
        action["capability"] == "intent.complete"
            && action["coglet"] == self.event["payload"]["executor"]
            && action["correlation_id"] == self.event["correlation_id"]
            && action["deadline"] == self.execution.local_deadline
            && [
                "request", "owner", "executor", "turn", "call", "epoch", "deadline",
            ]
            .iter()
            .all(|k| action["args"][k] == self.event["payload"][k])
    }
}
#[cfg(feature = "device")]
pub(super) struct LiveWorkAdmission {
    evidence: crate::WorkExecutionEvidence,
    peer: PeeringSession,
    router: crate::surface::NativeEntryBinding,
}
impl RuntimeService {
    /// Trusted-local source watermark observation, not a reservation or permission.
    /// Admission rechecks it in the sole receiver WAL; an uncommitted value has
    /// disclosed nothing and an attempted request is never retried.
    pub fn next_work_source_sequence(&self, source: &str) -> Result<u64> {
        self.state
            .surface_sequences
            .get(source)
            .map_or(0, |v| v.0)
            .checked_add(1)
            .ok_or_else(|| "Work source sequence exhausted".into())
    }
    /// Slot observation only, not reservation/permission; recheck after durable burn.
    pub fn check_calibrated_work_slot(&self) -> Result<()> {
        self.expired_work_queue().map(|_| ())
    }
    fn expired_work_queue(&self) -> Result<Vec<(u64, String)>> {
        #[cfg(feature = "native-engine")]
        if self.detached_execution {
            return Err("unavailable: Work native reservation active".into());
        }
        if self.state.runtime.unresolved_attempt.is_some() {
            return Err("unavailable: Work receiver has unresolved custody".into());
        }
        let mut expired = Vec::new();
        for (ordinal, event) in self.state.router.entries() {
            let id = event["payload"]["request"]
                .as_str()
                .ok_or("unavailable: queued non-Work event")?;
            let admissions = &self.state.work_admissions;
            let a = admissions
                .get(id)
                .ok_or("unavailable: queued non-Work event")?;
            let now = self.watched_clock_observation()?;
            if event != &a.event
                || now.instance() != a.executor_instance
                || now.anchor() != a.execution.mapping.executor_anchor
                || now.logical_us() < a.execution.local_deadline
            {
                return Err("unavailable: Work receiver has queued custody".into());
            }
            expired.push((*ordinal, id.into()));
        }
        Ok(expired)
    }
    /// Only the first calibrated join may create a delivery for this ID.
    /// This is an ingress guard, not the guest-input retirement guard.
    pub(super) fn check_work_assignment_ingress(state: &ServiceState, event: &Value) -> Result<()> {
        if event["kind"] == "intent.assign"
            && event["payload"]["request"]
                .as_str()
                .is_some_and(|id| state.work_admissions.contains_key(id))
        {
            return Err("permission_denied: original Work already admitted".into());
        }
        Ok(())
    }
    fn work_projection(state: &ServiceState) -> Result<RequestClocks> {
        let runtime = state
            .staged_boundary
            .as_ref()
            .map_or(&state.runtime, |s| &s.runtime);
        match runtime.files.files().get(PROJECTION_PATH) {
            None => Ok(RequestClocks::default()),
            Some(raw) => RequestClocks::decode(&crate::filesystem::decode_hex(raw)?)
                .ok_or_else(|| "invalid retained Work projection".into()),
        }
    }
    pub(super) fn validate_work_admissions(
        state: &ServiceState,
        records: Option<&[Value]>,
    ) -> Result<()> {
        if state.work_admissions.len() > MAX_REQUESTS {
            return Err("invalid Work admission capacity".into());
        }
        let projections = Self::work_projection(state)?;
        for (id, a) in &state.work_admissions {
            let body = &a.event["payload"];
            if let Some(ask) = &a.ask {
                let config: Value = serde_json::from_slice(
                    &hex::decode(a.config.as_ref().ok_or("Work configuration missing")?)
                        .map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string())?;
                validate("llm-request", &ask.request)?;
                if body["kind"] != "ask"
                    || ask.timer != json!({"id":id,"at":a.execution.local_deadline})
                    || ask.request["model"] != config["route"]
                    || ask.request["input"] != json!({"prompt":body["text"]})
                    || ask.request["correlation_id"] != a.event["correlation_id"]
                    || records.is_some_and(|records| {
                        !records.iter().any(|r| {
                            r["events"] == json!([a.event])
                                && r["llm_requests"] == json!([ask.request])
                                && r["timers"] == json!([ask.timer])
                        })
                    })
                {
                    return Err("invalid retained Work ask binding".into());
                }
                if let Some(wake) = &ask.wake {
                    let runtime = state
                        .staged_boundary
                        .as_ref()
                        .map_or(&state.runtime, |s| &s.runtime);
                    let rows = crate::boundary::inbox_with_profile(
                        &runtime.files,
                        state.contract_profile,
                    )?;
                    let row = wake["payload"]["index"]
                        .as_u64()
                        .and_then(|i| rows.get(i as usize))
                        .ok_or("Work reply row missing")?;
                    if wake["kind"] != "runtime.inbox"
                        || wake["source"] != state.runtime.manifest["id"]
                        || wake["correlation_id"] != a.event["correlation_id"]
                        || wake["payload"]["id"] != row["id"]
                        || row["sender"] != config["llm_sender"]
                        || row["event"]["kind"] != "llm.reply"
                        || row["event"]["correlation_id"] != ask.request["correlation_id"]
                        || row["event"]["payload"]["request_id"] != ask.request["id"]
                    {
                        return Err("invalid retained Work reply binding".into());
                    }
                }
            }
            let action = json!({"capability":"intent.request","coglet":a.origin,
                "args":body,"correlation_id":a.event["correlation_id"]});
            let row = RequestClock {
                body: body.clone(),
                correlation: a.event["correlation_id"]
                    .as_str()
                    .ok_or("missing Work correlation")?
                    .into(),
                mapping: a.execution.mapping.clone(),
            };
            let instance = |s: &str| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            };
            if a.event["kind"] != "intent.assign"
                || body["request"] != *id
                || body["executor"] != state.runtime.manifest["id"]
                || a.source_epoch == 0
                || !instance(&a.origin_instance)
                || !instance(&a.executor_instance)
                || a.origin != a.execution.mapping.origin
                || !row.valid(id)
                || projections.requests.get(id) != Some(&row)
                || Self::work_request_binding_pin(&action)? != a.binding_sha256
                || !a.execution.current(
                    Some(&row.mapping),
                    body["deadline"].as_u64().ok_or("missing Work deadline")?,
                    row.mapping.executor_after,
                )
            {
                return Err("invalid retained Work admission".into());
            }
        }
        Ok(())
    }

    /// Trusted-local admission only. The caller must own the exact current Store
    /// request/WorkLink/Witness writer. `recheck` is SQL-free and is invoked under
    /// coordinator custody immediately before the sole receiver WAL commit.
    /// A failed/late return never authorizes retry of an already committed ID.
    #[cfg(feature = "device")]
    pub fn admit_calibrated_work(
        &mut self,
        router: &crate::SurfaceSession,
        peer: &PeeringSession,
        event: &Value,
        evidence: crate::WorkExecutionEvidence,
        recheck: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        self.require_deliverable()?;
        let router_binding = router.native_entry_binding();
        router_binding.check_transport()?;
        let mapping = evidence.deadline().mapping.clone();
        let now = evidence
            .check_current(self, peer, Some(&mapping))?
            .logical_us();
        let id = evidence.request().to_owned();
        let cfg_hex = self
            .state
            .runtime
            .files
            .files()
            .get("/code/fast-loop/work.json")
            .ok_or("Work consumer configuration missing")?;
        let cfg: Value = serde_json::from_slice(&crate::filesystem::decode_hex(cfg_hex)?)
            .map_err(|e| e.to_string())?;
        if event["kind"] != "intent.assign"
            || event["payload"] != *evidence.request_body()
            || event["correlation_id"] != evidence.correlation()
            || event["source"] != router.surface()
            || cfg["router_source"] != router.surface()
            || cfg["owner"] != event["payload"]["owner"]
            || cfg["executor"] != self.state.runtime.manifest["id"]
            || self.state.work_retirements.contains_key(&id)
            || self.state.runtime.unresolved_attempt.is_some()
            || self.state.runtime.pending_actions.values().any(|a| {
                a["capability"] != "intent.complete"
                    || a["args"]["request"]
                        .as_str()
                        .is_none_or(|id| !self.state.work_admissions.contains_key(id))
            })
            || !self.state.runtime.pending_llm.is_empty()
        {
            return Err("permission_denied: calibrated Work binding or custody mismatch".into());
        }
        if self.state.work_admissions.contains_key(&id) {
            return Err("conflict: original Work already admitted".into());
        }
        if self.state.work_admissions.len() >= MAX_REQUESTS {
            return Err("resource_exhausted: Work admission ledger full".into());
        }
        let seen = |e: &Value| e["kind"] == "intent.assign" && e["payload"]["request"] == id;
        if self.state.router.entries().any(|(_, e)| seen(e))
            || self
                .store
                .records()
                .iter()
                .any(|r| r["events"].as_array().is_some_and(|es| es.iter().any(seen)))
            || crate::boundary::inbox_with_profile(
                &self
                    .state
                    .staged_boundary
                    .as_ref()
                    .map_or(&self.state.runtime, |s| &s.runtime)
                    .files,
                self.state.contract_profile,
            )?
            .iter()
            .any(|m| seen(&m["event"]))
        {
            return Err(
                "permission_denied: previously delivered Work cannot acquire calibration".into(),
            );
        }
        let expired = self.expired_work_queue()?;
        let admission = WorkAdmission {
            event: event.clone(),
            origin: evidence.origin().into(),
            binding_sha256: evidence.binding_sha256().into(),
            origin_instance: evidence.origin_instance().into(),
            executor_instance: evidence.executor_instance().into(),
            source_epoch: router.grant_epoch(),
            execution: evidence.deadline().clone(),
            fenced: false,
            ask: None,
            config: Some(cfg_hex.clone()),
            code: self
                .state
                .runtime
                .files
                .files()
                .get("/code/bin/step.wasm")
                .map(|code| digest(code.as_bytes())),
            manifest: Some(self.state.runtime.manifest.clone()),
        };
        let mut rows = Self::work_projection(&self.state)?;
        if rows.requests.contains_key(&id) {
            return Err("conflict: Work projection already retained".into());
        }
        let row = RequestClock {
            body: evidence.request_body().clone(),
            correlation: evidence.correlation().into(),
            mapping,
        };
        if !row.valid(&id) {
            return Err("invalid Work projection binding".into());
        }
        rows.requests.insert(id.clone(), row);
        // Canonical Value encoding is the replay contract, not struct field order.
        let after = hex::encode(
            serde_json::to_vec(&serde_json::to_value(rows).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?,
        );
        self.record_surface_event_joined_checked(router, event, now, |next| {
            // Expiration is a no-execution tombstone, not completion/retry.
            // Preserve every historical event and projection in the original WAL.
            next.router.retain_ordinals(|o| !expired.iter().any(|(old, _)| *old == o));
            for (ordinal, _) in &expired { next.private_events.remove(ordinal); }
            for (_, id) in &expired { next.work_admissions.get_mut(id).ok_or("missing expired Work")?.fenced = true; }
            if !next.router.entries().any(|(_, e)| e == event) { return Err("Work assignment was not queued".into()); }
            let mut staged = next.staged_boundary.take().unwrap_or_else(|| StagedBoundary { changes: Vec::new(), runtime: next.runtime.clone() });
            let change = json!({"actor":next.runtime.manifest["id"],"target":next.runtime.manifest["id"],
                "audit_id":id,"ticket":null,"method":"runtime.work_clock","path":PROJECTION_PATH,
                "before":staged.runtime.files.files().get(PROJECTION_PATH),"after":after});
            staged.runtime.apply_boundary_changes(std::slice::from_ref(&change))?;
            staged.changes.push(change);
            next.staged_boundary = Some(staged);
            next.work_admissions.insert(id.clone(), admission);
            // Existing asks were authenticated from durable records on open; this
            // trusted live join creates only a new, not-yet-executed admission.
            Self::validate_work_admissions(next, None)
        }, |service| {
            recheck()?;
            router_binding.check_transport()?;
            evidence.check_current(service, peer, Some(&evidence.deadline().mapping))?;
            router.authorize(&mapping_executor(&evidence), "intent.assign", "event", service.watched_clock_observation()?.logical_us())?;
            Ok(())
        })?;
        self.live_work_admissions.insert(
            id.clone(),
            LiveWorkAdmission {
                evidence,
                peer: peer.clone(),
                router: router_binding,
            },
        );
        self.check_calibrated_work(&id)?;
        self.active_work_request = Some(id);
        Ok(())
    }

    /// Read-only native liveness observation, NOT an execution/effect permit.
    /// The mapping is independently read from the retained exact request row.
    #[cfg(feature = "device")]
    pub fn check_calibrated_work(&self, request: &str) -> Result<u64> {
        self.check_work_binding(request, false)
    }
    #[cfg(feature = "device")]
    fn check_work_binding(&self, request: &str, cleanup: bool) -> Result<u64> {
        let live = self
            .live_work_admissions
            .get(request)
            .ok_or("live Work evidence missing")?;
        let a = self
            .state
            .work_admissions
            .get(request)
            .ok_or("Work admission missing")?;
        let rows = Self::work_projection(&self.state)?;
        let row = rows
            .requests
            .get(request)
            .ok_or("Work projection missing")?;
        live.router.check_transport()?;
        let e = &live.evidence;
        if a.config.as_ref().is_some_and(|cfg| {
            self.state
                .runtime
                .files
                .files()
                .get("/code/fast-loop/work.json")
                != Some(cfg)
        }) || a.code.as_ref().is_some_and(|code| {
            self.state
                .runtime
                .files
                .files()
                .get("/code/bin/step.wasm")
                .map(|current| digest(current.as_bytes()))
                .as_ref()
                != Some(code)
        }) || a
            .manifest
            .as_ref()
            .is_some_and(|m| *m != self.state.runtime.manifest)
            || a.fenced
            || live.router.surface != a.event["source"]
            || live.router.epoch != a.source_epoch
            || row.body != *e.request_body()
            || row.correlation != e.correlation()
            || a.execution != *e.deadline()
            || a.origin != e.origin()
            || a.binding_sha256 != e.binding_sha256()
            || a.origin_instance != e.origin_instance()
            || a.executor_instance != e.executor_instance()
            || self.surface_epoch(a.event["source"].as_str().ok_or("missing Work source")?)
                != a.source_epoch
            || self.state.work_retirements.contains_key(request)
        {
            return Err("permission_denied: original Work receiver fenced".into());
        }
        Ok(if cleanup {
            e.check_cleanup(self, &live.peer, Some(&row.mapping))?
        } else {
            e.check_current(self, &live.peer, Some(&row.mapping))?
        }
        .logical_us())
    }
    /// Expiry permits only retirement of the original still-pending native ask.
    /// Presence is independently retained in the original WAL, not caller input.
    pub(crate) fn current_work_cleanup(&self) -> Result<bool> {
        let Some(id) = &self.active_work_request else {
            return Ok(false);
        };
        let a = self
            .state
            .work_admissions
            .get(id)
            .ok_or("Work admission missing")?;
        let now = self.watched_clock_observation()?.logical_us();
        if now < a.execution.local_deadline {
            return Ok(false);
        }
        #[cfg(not(feature = "device"))]
        return Err("live Work evidence requires device".into());
        #[cfg(feature = "device")]
        self.check_work_binding(id, true)?;
        let ask = a.ask.as_ref().ok_or("expired Work is not pending ask")?;
        if a.event["payload"]["kind"] != "ask"
            || ask.wake.is_some()
            || self
                .state
                .runtime
                .pending_llm
                .get(ask.request["id"].as_str().ok_or("LLM id")?)
                != Some(&ask.request)
            || self.state.runtime.pending_timers.get(id) != Some(&ask.timer)
            || self.state.staged_boundary.is_some()
        {
            return Err("permission_denied: Work cleanup is not pending".into());
        }
        Ok(true)
    }
    /// Read-only timer-retirement status for the original joined host owner.
    #[cfg(feature = "device")]
    pub fn calibrated_work_cleanup_pending(&self, request: &str) -> Result<bool> {
        if self.active_work_request.as_deref() != Some(request) {
            return Err("Work request is not active".into());
        }
        self.current_work_cleanup()
    }
    #[cfg(feature = "device")]
    pub fn calibrated_work_cleanup_complete(&self, request: &str) -> bool {
        self.state
            .work_admissions
            .get(request)
            .is_some_and(|a| a.fenced && a.ask.is_some())
            && self.active_work_request.is_none()
            && self.state.runtime.unresolved_attempt.is_none()
            && self.state.runtime.pending_llm.is_empty()
            && !self.state.runtime.pending_timers.contains_key(request)
    }
    fn is_work_cleanup_event(&self, event: &Value, id: &str) -> bool {
        let a = &self.state.work_admissions[id];
        event["kind"] == "runtime.timer"
            && event["source"] == self.state.runtime.manifest["id"]
            && event["correlation_id"] == id
            && event["payload"] == json!({"id":id,"at":a.execution.local_deadline})
            && event["logical_time"]
                .as_u64()
                .is_some_and(|t| t >= a.execution.local_deadline)
            && self.state.router.events().any(|retained| retained == event)
    }

    /// Require the original calibration Session, not an equal-looking enrolled peer.
    #[cfg(feature = "device")]
    pub fn check_calibrated_work_peer(&self, request: &str, peer: &PeeringSession) -> Result<()> {
        let admissions = &self.live_work_admissions;
        let live = admissions
            .get(request)
            .ok_or("live Work evidence missing")?;
        if !live.evidence.is_current_for(peer) {
            return Err("permission_denied: Work peer changed".into());
        }
        self.check_calibrated_work(request).map(|_| ())
    }
    /// Read-only custody, not effect/export permission without live receiver + Store.
    #[cfg(feature = "device")]
    pub fn calibrated_work_custody(&self, request: &str) -> Result<Value> {
        self.check_calibrated_work(request)?;
        let admissions = &self.state.work_admissions;
        let a = admissions.get(request).ok_or("Work admission missing")?;
        Ok(
            json!({"event":a.event,"execution":a.execution,"origin_instance":a.origin_instance,
            "executor_instance":a.executor_instance,"binding_sha256":a.binding_sha256}),
        )
    }
    /// Materialize only the original committed completion at a trusted-local
    /// Store boundary. Generic surface publication remains closed, also on reopen.
    #[cfg(feature = "device")]
    pub fn calibrated_work_completion(&self, request: &str) -> Result<Value> {
        self.check_calibrated_work(request)?;
        if self.state.runtime.unresolved_attempt.is_some() {
            return Err("unavailable: unresolved Work attempt".into());
        }
        let a = &self.state.work_admissions[request];
        let mut actions =
            self.state.runtime.pending_actions.values().filter(|v| {
                v["capability"] == "intent.complete" && v["args"]["request"] == request
            });
        let result = actions.next().ok_or("Work completion missing")?;
        if actions.next().is_some() || !a.matches_completion(result) {
            return Err("permission_denied: original Work completion mismatch".into());
        }
        Ok(result.clone())
    }
    #[cfg(feature = "device")]
    pub fn calibrated_work_configuration(&self, request: &str) -> Result<Value> {
        self.check_calibrated_work(request)?;
        let raw = self.state.work_admissions[request]
            .config
            .as_ref()
            .ok_or("Work configuration missing")?;
        serde_json::from_slice(&hex::decode(raw).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())
    }
    /// Exact committed pending request; requires the original live receiver evidence.
    #[cfg(feature = "device")]
    pub fn calibrated_work_llm(&self, request: &str) -> Result<Value> {
        self.check_calibrated_work(request)?;
        let ask = self.state.work_admissions[request]
            .ask
            .as_ref()
            .ok_or("Work ask missing")?;
        if self.active_work_request.as_deref() != Some(request)
            || ask.wake.is_some()
            || self.state.runtime.unresolved_attempt.is_some()
            || self
                .state
                .runtime
                .pending_llm
                .get(ask.request["id"].as_str().ok_or("LLM id")?)
                != Some(&ask.request)
        {
            return Err("permission_denied: Work ask not pending".into());
        }
        Ok(ask.request.clone())
    }
    /// Trusted-local reply boundary under the sole current Store writer. The SQL
    /// receipt must already be committed. No SQL commit follows this WAL write.
    #[cfg(feature = "device")]
    pub fn stage_calibrated_work_reply(
        &mut self,
        request: &str,
        sender: &str,
        reply: &Value,
        recheck: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        self.require_deliverable()?;
        let original = self.calibrated_work_llm(request)?;
        let a = &self.state.work_admissions[request];
        let cfg: Value = serde_json::from_slice(
            &hex::decode(a.config.as_ref().ok_or("Work config missing")?)
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        validate("llm-reply", reply)?;
        if reply["request_id"] != original["id"]
            || cfg["llm_sender"] != sender
            || (reply["status"] == "succeeded"
                && reply["output"]["text"]
                    .as_str()
                    .is_none_or(|text| text.is_empty() || text.len() > 4096))
        {
            return Err("permission_denied: Work reply binding mismatch".into());
        }
        let now = self.check_calibrated_work(request)?;
        let mut next = self.state.clone();
        let event = json!({"source":sender,"kind":"llm.reply","seq":crate::boundary::inbox_with_profile(&next.staged_boundary.as_ref().map_or(&next.runtime,|s| &s.runtime).files,next.contract_profile)?.len(),"logical_time":now,
            "correlation_id":original["correlation_id"],"payload":reply});
        // hub.inbox is the canonical provider boundary, with router provenance.
        Self::stage_inbox(&mut next, event, now, "hub.inbox", sender, &original["id"])?;
        let wake = next
            .router
            .events()
            .last()
            .ok_or("missing Work reply wake")?
            .clone();
        next.work_admissions
            .get_mut(request)
            .unwrap()
            .ask
            .as_mut()
            .unwrap()
            .wake = Some(wake);
        let encoded = serde_json::to_value(&next).map_err(|e| e.to_string())?;
        recheck()?;
        self.check_calibrated_work(request)?;
        self.store.commit(&encoded, None)?;
        self.state = next;
        Ok(())
    }
    pub(super) fn retain_work_result(
        &self,
        next: &mut ServiceState,
        record: &Value,
    ) -> Result<bool> {
        let Some(id) = &self.active_work_request else {
            return Ok(false);
        };
        self.check_calibrated_work_result(record)?;
        if self.current_work_cleanup()? {
            let ask = self.state.work_admissions[id]
                .ask
                .as_ref()
                .ok_or("Work ask missing")?;
            if next
                .runtime
                .pending_llm
                .contains_key(ask.request["id"].as_str().ok_or("LLM id")?)
            {
                return Err("Work cleanup did not retire original LLM request".into());
            }
            next.work_admissions
                .get_mut(id)
                .ok_or("Work admission missing")?
                .fenced = true;
            return Ok(false);
        }
        let requests = record["llm_requests"]
            .as_array()
            .ok_or("missing LLM output")?;
        if let Some(request) = requests.first() {
            next.work_admissions
                .get_mut(id)
                .ok_or("Work admission missing")?
                .ask = Some(WorkAsk {
                request: request.clone(),
                timer: record["timers"][0].clone(),
                wake: None,
            });
            Ok(true)
        } else {
            Ok(false)
        }
    }
    /// Only the explicitly selected live request, never historical rows, is current.
    pub(crate) fn current_work_entry(&self) -> Result<Option<(Value, u64)>> {
        let Some(id) = &self.active_work_request else {
            return Ok(None);
        };
        #[cfg(feature = "device")]
        if !self.current_work_cleanup()? {
            self.check_calibrated_work(id)?;
        }
        #[cfg(not(feature = "device"))]
        return Err("unavailable: live Work evidence requires device".into());
        #[cfg(feature = "device")]
        {
            let admissions = &self.state.work_admissions;
            let a = admissions.get(id).ok_or("Work admission missing")?;
            Ok(Some((a.event.clone(), a.execution.local_deadline)))
        }
    }
    pub(super) fn refuse_work_llm_inbox(state: &ServiceState, event: &Value) -> Result<()> {
        if event["kind"] == "llm.reply"
            && state.work_admissions.values().any(|a| {
                a.ask
                    .as_ref()
                    .is_some_and(|ask| ask.request["id"] == event["payload"]["request_id"])
            })
        {
            return Err("permission_denied: Work LLM requires joined reply writer".into());
        }
        Ok(())
    }
    // Generic execution/recovery can never borrow a calibrated native permit.
    pub(super) fn refuse_unjoined_work(&self) -> Result<()> {
        if !self.state.work_admissions.is_empty() || self.active_work_request.is_some() {
            return Err("unavailable: calibrated Work requires joined native execution".into());
        }
        Ok(())
    }
    pub(super) fn require_work_execution_supported(&self) -> Result<()> {
        #[cfg(feature = "native-engine")]
        if self.calibrated_native_prepare
            && self.current_work_entry()?.is_some()
            && self.entry_authority.is_some()
        {
            return Ok(());
        }
        self.refuse_unjoined_work()
    }
    pub(super) fn check_calibrated_work_inputs(&self, inputs: &Value) -> Result<()> {
        let Some((event, deadline)) = self.current_work_entry()? else {
            return Ok(());
        };
        let events = inputs["events"].as_array().ok_or("missing Work events")?;
        let id = self
            .active_work_request
            .as_ref()
            .ok_or("missing active Work")?;
        let a = &self.state.work_admissions[id];
        if self.current_work_cleanup()? {
            if events.len() != 1
                || !self.is_work_cleanup_event(&events[0], id)
                || inputs["logical_time"].as_u64().is_none_or(|t| t < deadline)
                || inputs["grants"] != json!([])
            {
                return Err("permission_denied: unsupported Work cleanup input".into());
            }
            return Ok(());
        }
        let expected = a.ask.as_ref().map_or(Some(&event), |ask| ask.wake.as_ref());
        if events.len() != 1
            || expected != events.first()
            || !matches!(
                event["payload"]["kind"].as_str(),
                Some("ask" | "remember" | "recall")
            )
            || inputs["logical_time"]
                .as_u64()
                .is_none_or(|now| now >= deadline)
            || inputs["grants"].as_array().is_none_or(|gs| {
                gs.iter().any(|g| {
                    g != "intent.complete"
                        && g != "intent.assign"
                        && !(g == "llm.complete" && event["payload"]["kind"] == "ask")
                })
            })
        {
            return Err("permission_denied: unsupported calibrated Work input".into());
        }
        Ok(())
    }
    pub(super) fn check_calibrated_work_result(&self, record: &Value) -> Result<()> {
        let Some(id) = &self.active_work_request else {
            return Ok(());
        };
        self.current_work_entry()?;
        self.check_calibrated_work_inputs(record)?;
        let admission = &self.state.work_admissions[id];
        let requests = record["llm_requests"]
            .as_array()
            .ok_or("missing LLM output")?;
        let timers = record["timers"].as_array().ok_or("missing timers")?;
        let actions = record["actions"].as_array().ok_or("missing actions")?;
        if self.current_work_cleanup()? {
            if record["status"] != "committed"
                || !requests.is_empty()
                || !timers.is_empty()
                || !actions.is_empty()
            {
                return Err("permission_denied: Work cleanup cannot produce effects".into());
            }
            return Ok(());
        }
        let pending = admission.event["payload"]["kind"] == "ask"
            && admission.ask.is_none()
            && requests.len() == 1
            && timers.len() == 1
            && actions.is_empty();
        if pending {
            let cfg: Value = serde_json::from_slice(
                &hex::decode(admission.config.as_ref().ok_or("Work config missing")?)
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            let request = &requests[0];
            if request["capability"] != "llm.complete"
                || request["model"] != cfg["route"]
                || request["correlation_id"] != admission.event["correlation_id"]
                || request["input"] != json!({"prompt":admission.event["payload"]["text"]})
                || timers[0] != json!({"id":id,"at":admission.execution.local_deadline})
            {
                return Err("permission_denied: Work ask output binding mismatch".into());
            }
        } else if !requests.is_empty()
            || !timers.is_empty()
            || actions.len() != 1
            || !admission.matches_completion(&actions[0])
            || (admission.ask.is_none()
                && admission.event["payload"]["kind"] == "ask"
                && actions[0]["args"]["status"] == "succeeded")
        {
            return Err("permission_denied: unsupported calibrated Work output".into());
        }
        Ok(())
    }
}
#[cfg(feature = "device")]
fn mapping_executor(e: &crate::WorkExecutionEvidence) -> String {
    e.deadline().mapping.executor.clone()
}
