//! Trusted-local original-Work no-reexecution custody. This is not completion.
use super::*;

/// Exact retained custody supplied by the authenticated Store operator. This
/// value alone is NOT proof and confers no execution/retirement authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkRetirementBinding {
    pub request: Value,
    pub request_digest: String,
    pub link: Value,
    pub link_digest: String,
    pub witness_digest: String,
    pub local_deadline: u64,
    pub native_identity: Value,
    pub native_install_binding: Value,
}

/// Produced only from a committed barrier on a validated, exclusively owned
/// native runtime. The borrow keeps that WAL owner alive through composition.
/// Deliberately not Clone, Deserialize, Serialize or caller-constructible.
/// Generic RuntimeService opens cannot mint an admitted native proof:
/// ```compile_fail
/// fn forge(s: &mut coglet_runtime::RuntimeService, b: coglet_runtime::WorkRetirementBinding) {
///     s.retire_unentered_work(b).unwrap();
/// }
/// ```
pub struct WorkRetirementReceipt<'a> {
    _owner: &'a RuntimeService,
    binding: &'a WorkRetirementBinding,
    // Set only by DeviceHandler after authenticating its canonical managed WAL.
    custodian: Option<(String, String)>,
}
impl WorkRetirementReceipt<'_> {
    pub fn binding(&self) -> &WorkRetirementBinding {
        self.binding
    }
    pub fn custodian(&self) -> Option<(&str, &str)> {
        self.custodian
            .as_ref()
            .map(|(router, device)| (router.as_str(), device.as_str()))
    }
    #[cfg(feature = "device")]
    pub(crate) fn admit(mut self, router: String, device: String) -> Self {
        self.custodian = Some((router, device));
        self
    }
}

impl WorkRetirementBinding {
    pub(super) fn request_id(&self) -> Result<&str> {
        self.request["request"]
            .as_str()
            .ok_or_else(|| "missing original Work request".into())
    }
    pub(super) fn validate(
        &self,
        state: &ServiceState,
        catalog: &TrustedExtensionCatalog,
    ) -> Result<()> {
        catalog.check("intent.assign", "event", false, &self.request)?;
        let hex = |s: &str, n: usize| {
            s.len() == n
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        if !hex(self.request_id()?, 32)
            || !hex(&self.request_digest, 64)
            || !hex(&self.link_digest, 64)
            || !hex(&self.witness_digest, 64)
            || digest(&cbor(&self.request)?) != self.request_digest
            || digest(&cbor(&self.link)?) != self.link_digest
            || self.request["executor"] != state.runtime.manifest["id"]
            || !self.link.is_object()
            || state.managed.as_ref().map(|m| m.identity()) != Some(&self.native_identity)
            || state.managed.as_ref().map(|m| m.work_install_binding())
                != Some(self.native_install_binding.clone())
        {
            return Err("original Work retirement binding mismatch".into());
        }
        Ok(())
    }
}

impl RuntimeService {
    #[cfg(feature = "device")]
    pub(crate) fn bind_original_work(
        &self,
        request: Value,
        link: Value,
        witness_digest: String,
        local_deadline: u64,
    ) -> Result<WorkRetirementBinding> {
        let managed = self
            .state
            .managed
            .as_ref()
            .ok_or("unmanaged original Work WAL")?;
        let binding = WorkRetirementBinding {
            request_digest: digest(&cbor(&request)?),
            link_digest: digest(&cbor(&link)?),
            request,
            link,
            witness_digest,
            local_deadline,
            native_identity: managed.identity().clone(),
            native_install_binding: managed.work_install_binding(),
        };
        binding.validate(&self.state, &self.catalog)?;
        Ok(binding)
    }

    /// Install only in a demonstrably unentered retained runtime. No clear,
    /// cancellation, clock change, guest call or synthetic receipt is performed.
    /// Store MUST independently authorize the exact original binding under its
    /// writer/current Authority before calling and composing this operation.
    #[cfg(feature = "device")]
    pub(crate) fn retire_unentered_work(
        &mut self,
        binding: WorkRetirementBinding,
    ) -> Result<WorkRetirementReceipt<'_>> {
        binding.validate(&self.state, &self.catalog)?;
        let id = binding.request_id()?.to_owned();
        if let Some(old) = self.state.work_retirements.get(&id) {
            if old != &binding {
                return Err("conflict: original Work retirement is immutable".into());
            }
            return self.work_retirement_receipt(&id);
        }
        self.require_unentered_work_retirement()?;
        if self.state.work_retirements.len() >= 256 {
            return Err("resource_exhausted: Work retirement custody full".into());
        }
        let mut next = self.state.clone();
        next.work_retirements.insert(id.clone(), binding);
        self.store.commit(
            &serde_json::to_value(&next).map_err(|e| e.to_string())?,
            None,
        )?;
        self.state = next;
        self.work_retirement_receipt(&id)
    }

    /// Positive proof of the retained barrier, never inferred from absence.
    #[cfg(feature = "device")]
    pub(crate) fn work_retirement_receipt(
        &self,
        request: &str,
    ) -> Result<WorkRetirementReceipt<'_>> {
        if !self.store.is_healthy() {
            return Err("Work barrier WAL requires recovery".into());
        }
        let binding = self
            .state
            .work_retirements
            .get(request)
            .ok_or("original Work barrier absent")?;
        binding.validate(&self.state, &self.catalog)?;
        Ok(WorkRetirementReceipt {
            _owner: self,
            binding,
            custodian: None,
        })
    }

    #[cfg(feature = "device")]
    fn require_unentered_work_retirement(&self) -> Result<()> {
        #[cfg(feature = "native-engine")]
        if self.detached_execution {
            return Err("native execution already reserved".into());
        }
        #[cfg(feature = "device")]
        if self.manage_executing || !self.state.receiver.is_pristine_for_work_retirement() {
            return Err("receiver custody prevents unentered Work retirement".into());
        }
        if !self.store.is_healthy()
            || !self.store.records().is_empty()
            || self.state.runtime.step != 0
            || self.state.runtime.unresolved_attempt.is_some()
            || self.state.runtime.sealed
            || !self.state.runtime.pending_actions.is_empty()
            || !self.state.runtime.pending_llm.is_empty()
            || !self.state.runtime.inbox_wakes.is_empty()
            || !self.state.router.is_empty()
            || self.state.staged_boundary.is_some()
            || !self.state.dispatches.is_empty()
            || !self.state.dispatch_order.is_empty()
            || !self.state.completed_segments.is_empty()
            || !self.state.guest_read_attempts.is_empty()
            || !self.state.guest_read_preparations.is_empty()
            || !self.state.heard_pending.is_empty()
            || !self.state.private_events.is_empty()
            || self
                .state
                .runtime
                .files
                .files()
                .keys()
                .any(|p| !p.starts_with("/code/"))
        {
            return Err("retirement requires an unentered original native runtime".into());
        }
        Ok(())
    }

    pub(super) fn work_publication_retired(state: &ServiceState, action: &Value) -> bool {
        // Calibrated completions are retained for audit only until an exact
        // request-bound final transport writer is implemented. Generic dispatch
        // must never export them, including after reopen or successor admission.
        (action["capability"] == "intent.complete"
            && action["args"]["request"].as_str().is_some_and(|r| {
                state.work_retirements.contains_key(r) || state.work_admissions.contains_key(r)
            }))
            || (action["capability"] == "speech.work_result"
                && state.work_admissions.values().any(|a| {
                    ["turn", "call", "epoch"]
                        .iter()
                        .all(|f| action["args"][f] == a.event["payload"][f])
                }))
            || (action["capability"] == "speech.work_result"
                && state.work_retirements.values().any(|b| {
                    ["turn", "call", "epoch"]
                        .iter()
                        .all(|f| action["args"][f] == b.request[f])
                }))
    }

    pub(super) fn check_work_event(state: &ServiceState, event: &Value) -> Result<()> {
        if event["kind"] == "intent.assign"
            && event["payload"]["request"]
                .as_str()
                .is_some_and(|r| state.work_retirements.contains_key(r))
        {
            return Err("permission_denied: original Work is administratively retired".into());
        }
        Ok(())
    }

    /// Final guest-input fence, shared by ordinary/database/detached batch
    /// preparation. Inbox materialization also checks before writing its bytes.
    pub(super) fn check_work_inputs(
        state: &ServiceState,
        events: &[Value],
        inputs: &Value,
    ) -> Result<()> {
        if state.work_retirements.is_empty() {
            return Ok(());
        }
        for event in events {
            Self::check_work_event(state, event)?;
        }
        let mut runtime = state.runtime.clone();
        if let Some(changes) = inputs["boundary"].as_array() {
            runtime.apply_boundary_changes(changes)?;
        }
        for message in crate::boundary::inbox_with_profile(&runtime.files, state.contract_profile)?
        {
            Self::check_work_event(state, &message["event"])?;
        }
        // Staged state is already materialized. Inspect it independently,
        // never apply the combined detached input boundary to it a second time.
        if let Some(staged) = &state.staged_boundary {
            for message in
                crate::boundary::inbox_with_profile(&staged.runtime.files, state.contract_profile)?
            {
                Self::check_work_event(state, &message["event"])?;
            }
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "device"))]
#[path = "work_retirement_tests.rs"]
mod tests;
