use super::*;
use coglet_hub::kernel::promotion::{
    BuiltCandidate, GateAuthority, GateReport, PromotionAuthority, PromotionCaller, TicketLink,
    TicketRules,
};
pub(super) struct Unsafe(pub(super) initial_native::FixtureAuthority);
impl GateAuthority for Unsafe {
    fn verify(&self, r: &GateReport, b: &GateBinding) -> coglet_hub::Result<()> {
        self.0.verify(r, b)
    }
}
impl PromotionAuthority for Unsafe {
    fn now_ms(&self) -> coglet_hub::Result<u64> {
        self.0.now_ms()
    }
    fn authorize(&self, c: &PromotionCaller, t: &str, o: &str) -> coglet_hub::Result<String> {
        self.0.authorize(c, t, o)
    }
    fn built_candidate(&self, b: &GateBinding) -> coglet_hub::Result<BuiltCandidate> {
        self.0.built_candidate(b)
    }
    fn compatibility(&self, _: &GateBinding, _: &BuiltCandidate) -> coglet_hub::Result<()> {
        Err(coglet_hub::Error::Denied)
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
