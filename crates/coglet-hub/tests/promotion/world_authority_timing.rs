//! Transparent bounded timing of the ORIGINAL authority. No cached decisions,
//! replacement clocks, SQL, or diagnostic I/O in a measured callback.
use coglet_hub::{Result, kernel::promotion::*};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Instant,
};

pub(super) struct TimedAuthority {
    inner: Arc<dyn PromotionAuthority>,
    measurements: Mutex<BTreeMap<&'static str, (u64, u128, u128)>>,
}
impl TimedAuthority {
    pub(super) fn new(inner: Arc<dyn PromotionAuthority>) -> Self {
        Self {
            inner,
            measurements: Mutex::new(BTreeMap::new()),
        }
    }
    fn call<T>(&self, name: &'static str, f: impl FnOnce() -> Result<T>) -> Result<T> {
        let start = Instant::now();
        let result = f();
        let elapsed = start.elapsed().as_micros();
        let mut measurements = self.measurements.lock().unwrap();
        let value = measurements.entry(name).or_default();
        value.0 = value.0.saturating_add(1);
        value.1 = value.1.saturating_add(elapsed);
        value.2 = value.2.max(elapsed);
        result
    }
    /// Caller must wait for the original Driver before any disk diagnostics.
    pub(super) fn retain(&self, phase: &str) {
        let Some(root) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") else {
            return;
        };
        let rows: Vec<Value> = self.measurements.lock().unwrap().iter().map(|(name, &(calls,total,max))|
            json!({"method":name,"calls":calls,"total_micros":total,"max_micros":max})).collect();
        std::fs::write(std::path::PathBuf::from(root).join(format!("authority-timing-{phase}.json")),
            serde_json::to_vec(&json!({"phase":phase,"methods":rows,
                "limitation":"cumulative outer callback timings; nested work not separately attributed; same original authority/results; no diagnosis of older runs"})).unwrap()).unwrap();
    }
}
impl GateAuthority for TimedAuthority {
    fn verify(&self, report: &GateReport, binding: &GateBinding) -> Result<()> {
        self.call("verify", || self.inner.verify(report, binding))
    }
}
impl PromotionAuthority for TimedAuthority {
    fn now_ms(&self) -> Result<u64> {
        self.call("now_ms", || self.inner.now_ms())
    }
    fn authorize(&self, caller: &PromotionCaller, target: &str, operation: &str) -> Result<String> {
        self.call("authorize", || {
            self.inner.authorize(caller, target, operation)
        })
    }
    fn built_candidate(&self, binding: &GateBinding) -> Result<BuiltCandidate> {
        self.call("built_candidate", || self.inner.built_candidate(binding))
    }
    fn approval(
        &self,
        caller: &PromotionCaller,
        binding: &GateBinding,
        request: &str,
        approval: &str,
    ) -> Result<()> {
        self.call("approval", || {
            self.inner.approval(caller, binding, request, approval)
        })
    }
    fn installed_manifest(
        &self,
        binding: &GateBinding,
    ) -> Result<Arc<coglet_runtime::InstalledManifestAdmission>> {
        self.call("installed_manifest", || {
            self.inner.installed_manifest(binding)
        })
    }
    fn compatibility(&self, binding: &GateBinding, built: &BuiltCandidate) -> Result<()> {
        self.call("compatibility", || self.inner.compatibility(binding, built))
    }
    fn executable_policy(
        &self,
        binding: &GateBinding,
        built: &BuiltCandidate,
        files: &BTreeMap<String, String>,
    ) -> Result<()> {
        self.call("executable_policy", || {
            self.inner.executable_policy(binding, built, files)
        })
    }
    fn ticket(
        &self,
        caller: &PromotionCaller,
        binding: &GateBinding,
        ticket: &TicketLink,
        proposal: &Value,
        built: &BuiltCandidate,
    ) -> Result<TicketRules> {
        self.call("ticket", || {
            self.inner.ticket(caller, binding, ticket, proposal, built)
        })
    }
}
