//! Once-only native receiver admission. The caller must retain the original
//! Store writer/current WorkLink Authority around this call. A receipt/projection
//! alone is never a guest, provider, dispatch or publication permission.
use super::*;
#[cfg(feature = "device")]
use coglet_types::work_clock::CLOCK_PATH;
use coglet_types::work_clock::ExecutionDeadline;

#[path = "work_execution_guard.rs"]
mod work_execution_guard;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WorkAdmission {
    event: Value,
    origin: String,
    binding_sha256: String,
    origin_instance: String,
    executor_instance: String,
    source_epoch: u64,
    execution: ExecutionDeadline,
}
impl RuntimeService {
    pub(super) fn validate_work_admissions(state: &ServiceState) -> Result<()> {
        if state.work_admissions.len() > 128 {
            return Err("invalid Work admission capacity".into());
        }
        for (id, a) in &state.work_admissions {
            let action = json!({"capability":"intent.request","coglet":a.origin,
                "args":a.event["payload"],"correlation_id":a.event["correlation_id"]});
            if a.event["kind"] != "intent.assign"
                || a.event["payload"]["request"] != *id
                || a.event["payload"]["executor"] != state.runtime.manifest["id"]
                || a.source_epoch == 0
                || a.origin_instance.len() != 64
                || a.executor_instance.len() != 64
                || Self::work_request_binding_pin(&action)? != a.binding_sha256
                || !a.execution.current(
                    Some(&a.execution.mapping),
                    a.event["payload"]["deadline"]
                        .as_u64()
                        .ok_or("Work deadline missing")?,
                    a.execution.mapping.executor_after,
                )
            {
                return Err("invalid retained Work admission".into());
            }
        }
        Ok(())
    }

    #[cfg(feature = "device")]
    pub fn admit_calibrated_work(
        &mut self,
        router: &crate::SurfaceSession,
        event: &Value,
        evidence: crate::WorkExecutionEvidence,
    ) -> Result<()> {
        self.require_deliverable()?;
        let now = evidence.check_current(self)?.logical_us();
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
            || !matches!(
                event["payload"]["kind"].as_str(),
                Some("ask" | "remember" | "recall")
            )
            || self.state.work_retirements.contains_key(&id)
        {
            return Err("permission_denied: calibrated Work binding mismatch".into());
        }
        // Never re-admit or renew an ID, including exact retry and reopen. The
        // retained record is available for reconciliation, not a new event lease.
        if self.state.work_admissions.contains_key(&id) {
            return Err("conflict: original Work already admitted".into());
        }
        if self.state.work_admissions.len() >= 128 {
            return Err("resource_exhausted: Work admission ledger full".into());
        }
        // Until the executor projection is request-indexed, never replace it,
        // even after expiry: a queued old assignment could otherwise acquire a
        // new meaning. This conservative WIP seam is not production rollout.
        if !self.state.work_admissions.is_empty() {
            return Err("unavailable: original Work projection already consumed".into());
        }
        // The current guest has one pending slot/one mapping. Refuse overlap.
        if self
            .work_execution
            .as_ref()
            .is_some_and(|old| old.check_current(self).is_ok())
        {
            return Err("unavailable: original Work admission still live".into());
        }
        let seen = |e: &Value| e["kind"] == "intent.assign" && e["payload"]["request"] == id;
        if self.state.router.entries().any(|(_, e)| seen(e))
            || self.store.records().iter().any(|r| {
                r["events"]
                    .as_array()
                    .is_some_and(|events| events.iter().any(seen))
            })
            || crate::boundary::inbox_with_profile(
                &self.state.runtime.files,
                self.state.contract_profile,
            )?
            .iter()
            .any(|m| seen(&m["event"]))
        {
            return Err(
                "permission_denied: previously delivered Work cannot acquire calibration".into(),
            );
        }
        let admission = WorkAdmission {
            event: event.clone(),
            origin: evidence.origin().into(),
            binding_sha256: evidence.binding_sha256().into(),
            origin_instance: evidence.origin_instance().into(),
            executor_instance: evidence.executor_instance().into(),
            source_epoch: router.grant_epoch(),
            execution: evidence.deadline().clone(),
        };
        let mapping =
            serde_json::to_value(&admission.execution.mapping).map_err(|e| e.to_string())?;
        let after = hex::encode(serde_json::to_vec(&mapping).map_err(|e| e.to_string())?);
        self.record_surface_event_joined(router, event, now, |next| {
            if !next.router.entries().any(|(_, e)| e == event) {
                return Err("permission_denied: Work assignment was not queued".into());
            }
            let mut staged = next.staged_boundary.take().unwrap_or_else(|| StagedBoundary {
                changes: Vec::new(), runtime: next.runtime.clone(),
            });
            let change = json!({"actor":next.runtime.manifest["id"],"target":next.runtime.manifest["id"],
                "audit_id":id,"ticket":null,"method":"runtime.work_clock","path":CLOCK_PATH,
                "before":staged.runtime.files.files().get(CLOCK_PATH),"after":after});
            staged.runtime.apply_boundary_changes(std::slice::from_ref(&change))?;
            staged.changes.push(change);
            next.staged_boundary = Some(staged);
            next.work_admissions.insert(id.clone(), admission);
            Ok(())
        })?;
        // The evidence is never serialized. Reopen retains only the once-only
        // tombstone/projection; it cannot recreate this live native observation.
        self.work_execution = Some(evidence);
        Ok(())
    }

    /// Fresh native deadline/source check; consumers must still hold their own
    /// Store/Authority/output custody. No caller-provided logical timestamp.
    #[cfg(feature = "device")]
    pub fn check_calibrated_work(&self, request: &str) -> Result<u64> {
        let evidence = self
            .work_execution
            .as_ref()
            .filter(|e| e.request() == request)
            .ok_or("unavailable: live Work evidence missing")?;
        let a = self
            .state
            .work_admissions
            .get(request)
            .ok_or("Work admission missing")?;
        if a.event["payload"] != *evidence.request_body()
            || a.event["correlation_id"] != evidence.correlation()
            || a.origin != evidence.origin()
            || a.binding_sha256 != evidence.binding_sha256()
            || a.origin_instance != evidence.origin_instance()
            || a.executor_instance != evidence.executor_instance()
            || a.execution != *evidence.deadline()
            || a.event["payload"]["executor"] != self.state.runtime.manifest["id"]
            || self.surface_epoch(a.event["source"].as_str().ok_or("Work source missing")?)
                != a.source_epoch
            || self.state.work_retirements.contains_key(request)
        {
            return Err("permission_denied: original Work receiver fenced".into());
        }
        Ok(evidence.check_current(self)?.logical_us())
    }
}
