use super::*;
use coglet_hub::kernel::promotion::{
    BuiltCandidate, GateAuthority, GateReport, PromotionAuthority, PromotionCaller, TicketLink,
    TicketRules,
};
// Fixture-only review/witness, never native Optimizer acceptance.
pub(super) struct ReviewedFixture(
    pub(super) initial_native::FixtureAuthority,
    pub(super) Option<Arc<coglet_runtime::InstalledManifestAdmission>>,
);
impl GateAuthority for ReviewedFixture {
    fn verify(&self, r: &GateReport, b: &GateBinding) -> coglet_hub::Result<()> {
        self.0.verify(r, b)
    }
}
impl PromotionAuthority for ReviewedFixture {
    fn installed_manifest(
        &self,
        _: &GateBinding,
    ) -> coglet_hub::Result<Arc<coglet_runtime::InstalledManifestAdmission>> {
        self.1.clone().ok_or(coglet_hub::Error::Denied)
    }
    fn now_ms(&self) -> coglet_hub::Result<u64> {
        self.0.now_ms()
    }
    fn authorize(&self, c: &PromotionCaller, t: &str, o: &str) -> coglet_hub::Result<String> {
        self.0.authorize(c, t, o)
    }
    fn built_candidate(&self, b: &GateBinding) -> coglet_hub::Result<BuiltCandidate> {
        self.0.built_candidate(b)
    }
    fn compatibility(&self, b: &GateBinding, c: &BuiltCandidate) -> coglet_hub::Result<()> {
        self.1.as_ref().ok_or(coglet_hub::Error::Denied)?;
        self.0.compatibility(b, c)
    }
    fn executable_policy(
        &self,
        b: &GateBinding,
        c: &BuiltCandidate,
        f: &BTreeMap<String, String>,
    ) -> coglet_hub::Result<()> {
        self.0.executable_policy(b, c, f)
    }
    fn approval(
        &self,
        c: &PromotionCaller,
        b: &GateBinding,
        p: &str,
        r: &str,
    ) -> coglet_hub::Result<()> {
        self.0.approval(c, b, p, r)
    }
    fn ticket(
        &self,
        c: &PromotionCaller,
        b: &GateBinding,
        t: &TicketLink,
        v: &Value,
        k: &BuiltCandidate,
    ) -> coglet_hub::Result<TicketRules> {
        self.0.ticket(c, b, t, v, k)
    }
}
