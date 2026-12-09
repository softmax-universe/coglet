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
}
#[cfg(feature = "device")]
pub(super) struct LiveWorkAdmission {
    evidence: crate::WorkExecutionEvidence,
    peer: PeeringSession,
    router: crate::surface::NativeEntryBinding,
}
impl RuntimeService {
    /// Scheduling exclusion only, never an admission/effect permit. The Store
    /// checks this under receiver custody BEFORE burning assigned/attempted.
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
            let a = self
                .state
                .work_admissions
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
    pub(super) fn validate_work_admissions(state: &ServiceState) -> Result<()> {
        if state.work_admissions.len() > MAX_REQUESTS {
            return Err("invalid Work admission capacity".into());
        }
        let projections = Self::work_projection(state)?;
        for (id, a) in &state.work_admissions {
            let body = &a.event["payload"];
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
            Self::validate_work_admissions(next)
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
        if a.fenced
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
        Ok(e.check_current(self, &live.peer, Some(&row.mapping))?
            .logical_us())
    }

    /// Final transport must be the original authenticated calibration session,
    /// not another currently enrolled connection to an equal-looking peer.
    #[cfg(feature = "device")]
    pub fn check_calibrated_work_peer(&self, request: &str, peer: &PeeringSession) -> Result<()> {
        let live = self
            .live_work_admissions
            .get(request)
            .ok_or("live Work evidence missing")?;
        if !live.evidence.is_current_for(peer) {
            return Err("permission_denied: Work peer changed".into());
        }
        self.check_calibrated_work(request).map(|_| ())
    }

    /// Read-only original custody. Never a transferable execution permit: every
    /// effect/disclosure still needs the live receiver plus current Store writer.
    #[cfg(feature = "device")]
    pub fn calibrated_work_custody(&self, request: &str) -> Result<Value> {
        self.check_calibrated_work(request)?;
        let a = self
            .state
            .work_admissions
            .get(request)
            .ok_or("Work admission missing")?;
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
        if actions.next().is_some()
            || result["coglet"] != a.event["payload"]["executor"]
            || result["correlation_id"] != a.event["correlation_id"]
            || result["deadline"] != a.execution.local_deadline
            || [
                "request", "owner", "executor", "turn", "call", "epoch", "deadline",
            ]
            .iter()
            .any(|k| result["args"][k] != a.event["payload"][k])
        {
            return Err("permission_denied: original Work completion mismatch".into());
        }
        Ok(result.clone())
    }

    /// Only the explicitly selected live request may authorize native execution.
    /// Never infer current authority from all historical admission rows.
    pub(crate) fn current_work_entry(&self) -> Result<Option<(Value, u64)>> {
        let Some(id) = &self.active_work_request else {
            return Ok(None);
        };
        #[cfg(feature = "device")]
        self.check_calibrated_work(id)?;
        #[cfg(not(feature = "device"))]
        return Err("unavailable: live Work evidence requires device".into());
        #[cfg(feature = "device")]
        {
            let a = self
                .state
                .work_admissions
                .get(id)
                .ok_or("Work admission missing")?;
            Ok(Some((a.event.clone(), a.execution.local_deadline)))
        }
    }

    // Generic execution/recovery can never borrow a calibrated native permit.
    pub(super) fn refuse_unjoined_work(&self) -> Result<()> {
        if !self.state.work_admissions.is_empty()
            || self.active_work_request.is_some()
            || self.state.router.entries().any(|(_, e)| {
                e["kind"] == "intent.assign"
                    && e["payload"]["request"]
                        .as_str()
                        .is_some_and(|id| self.state.work_admissions.contains_key(id))
            })
            || self
                .state
                .runtime
                .unresolved_attempt
                .as_ref()
                .is_some_and(|i| {
                    i["events"].as_array().is_some_and(|es| {
                        es.iter().any(|e| {
                            e["kind"] == "intent.assign"
                                && e["payload"]["request"]
                                    .as_str()
                                    .is_some_and(|id| self.state.work_admissions.contains_key(id))
                        })
                    })
                })
        {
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
        // This bounded slice supports only synchronous memory Work. Ask, timers,
        // inbox continuations, multi-request batching and provider I/O stay closed.
        if events.as_slice() != [event.clone()]
            || !matches!(
                event["payload"]["kind"].as_str(),
                Some("remember" | "recall")
            )
            || inputs["logical_time"]
                .as_u64()
                .is_none_or(|now| now >= deadline)
            || inputs["grants"].as_array().is_none_or(|gs| {
                gs.iter()
                    .any(|g| g != "intent.complete" && g != "intent.assign")
            })
        {
            return Err("permission_denied: unsupported calibrated Work input".into());
        }
        Ok(())
    }

    pub(super) fn check_calibrated_work_result(&self, record: &Value) -> Result<()> {
        let Some((event, deadline)) = self.current_work_entry()? else {
            return Ok(());
        };
        self.check_calibrated_work_inputs(record)?;
        if record["llm_requests"]
            .as_array()
            .is_none_or(|v| !v.is_empty())
            || record["timers"].as_array().is_none_or(|v| !v.is_empty())
            || record["actions"].as_array().is_none_or(|actions| {
                actions.iter().any(|a| {
                    a["capability"] != "intent.complete"
                        || a["coglet"] != event["payload"]["executor"]
                        || a["deadline"] != deadline
                        || a["correlation_id"] != event["correlation_id"]
                        || [
                            "request", "owner", "executor", "turn", "call", "epoch", "deadline",
                        ]
                        .iter()
                        .any(|k| a["args"][k] != event["payload"][k])
                })
            })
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
