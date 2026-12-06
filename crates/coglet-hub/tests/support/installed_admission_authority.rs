//! Explicit component-only wrapper around REAL receiver-created admission.
//! The delegate remains a fixture gate authority, never native evaluation proof.
use coglet_hub::{
    Error, Result,
    kernel::promotion::{
        BuiltCandidate, GateAuthority, GateBinding, GateReport, PromotionAuthority,
        PromotionCaller, TicketLink, TicketRules,
    },
};
use serde_json::Value;
use std::{collections::BTreeMap, sync::Arc};
pub struct WithManifest {
    pub inner: Arc<dyn PromotionAuthority>,
    pub manifest: Arc<coglet_runtime::InstalledManifestAdmission>,
}
impl GateAuthority for WithManifest {
    fn verify(&self, report: &GateReport, binding: &GateBinding) -> Result<()> {
        self.inner.verify(report, binding)
    }
}
impl PromotionAuthority for WithManifest {
    fn installed_manifest(
        &self,
        binding: &GateBinding,
    ) -> Result<Arc<coglet_runtime::InstalledManifestAdmission>> {
        if self.manifest.tree() != binding.candidate
            || self.manifest.basis().target() != binding.coglet
            || binding.base.as_deref() != Some(self.manifest.basis().tree())
        {
            return Err(Error::Denied);
        }
        Ok(self.manifest.clone())
    }
    fn now_ms(&self) -> Result<u64> {
        self.inner.now_ms()
    }
    fn authorize(&self, caller: &PromotionCaller, target: &str, operation: &str) -> Result<String> {
        self.inner.authorize(caller, target, operation)
    }
    fn built_candidate(&self, binding: &GateBinding) -> Result<BuiltCandidate> {
        self.inner.built_candidate(binding)
    }
    fn approval(
        &self,
        caller: &PromotionCaller,
        binding: &GateBinding,
        request: &str,
        reference: &str,
    ) -> Result<()> {
        self.inner.approval(caller, binding, request, reference)
    }
    fn compatibility(&self, binding: &GateBinding, built: &BuiltCandidate) -> Result<()> {
        self.inner.compatibility(binding, built)
    }
    fn executable_policy(
        &self,
        binding: &GateBinding,
        built: &BuiltCandidate,
        files: &BTreeMap<String, String>,
    ) -> Result<()> {
        if files != self.manifest.files() {
            return Err(Error::Denied);
        }
        self.inner.executable_policy(binding, built, files)
    }
    fn ticket(
        &self,
        caller: &PromotionCaller,
        binding: &GateBinding,
        ticket: &TicketLink,
        proposal: &Value,
        built: &BuiltCandidate,
    ) -> Result<TicketRules> {
        self.inner.ticket(caller, binding, ticket, proposal, built)
    }
}
