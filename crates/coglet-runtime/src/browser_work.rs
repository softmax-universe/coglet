//! Opt-in, in-process browser proof boundary. These observations are not leases,
//! private-export permits, bridge enrollment, or publication authority.
use crate::{Result, SurfaceSession};
pub use coglet_types::browser_work::BrowserBinding;

/// Authenticated installed consumer observation. Never constructible from JSON.
#[derive(Debug)]
pub struct BrowserRegistration {
    pub(crate) binding: BrowserBinding,
    pub(crate) revision: String,
    pub(crate) code_generation: u64,
    pub(crate) delegation_generation: u64,
    pub(crate) history_digest: String,
    pub(crate) router: String,
    pub(crate) device: String,
}
impl BrowserRegistration {
    pub fn binding(&self) -> &BrowserBinding {
        &self.binding
    }
    pub fn revision(&self) -> &str {
        &self.revision
    }
    pub fn code_generation(&self) -> u64 {
        self.code_generation
    }
    pub fn delegation_generation(&self) -> u64 {
        self.delegation_generation
    }
    pub fn router(&self) -> &str {
        &self.router
    }
    pub fn device(&self) -> &str {
        &self.device
    }
}

/// The existing browser receipt schema does not attest redirect-policy checks.
/// In particular, a successful snapshot is NOT an authenticated policy decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum BrowserPolicyOutcome {
    Unattested,
}

/// Redacted projection of a retained authenticated Dispatch, never guest evidence.
/// Serialize is for local durable custody only, not provider disclosure. No result,
/// URL, error text, title, nodes, or snapshot is retained in this projection.
#[derive(Debug, serde::Serialize)]
pub struct BrowserOperationEvidence {
    pub(crate) action_id: String,
    pub(crate) correlation_id: String,
    pub(crate) operation: String,
    pub(crate) arguments_sha256: String,
    pub(crate) consumer: String,
    pub(crate) adapter: String,
    pub(crate) binding: BrowserBinding,
    pub(crate) revision: String,
    pub(crate) code_generation: u64,
    pub(crate) delegation_generation: u64,
    pub(crate) grant_epoch: u64,
    pub(crate) prepared_at: u64,
    pub(crate) terminal_at: u64,
    pub(crate) accepted: bool,
    pub(crate) status: String,
    pub(crate) tab_id: Option<u64>,
    pub(crate) nav_seq: Option<u64>,
    pub(crate) policy: BrowserPolicyOutcome,
}
impl BrowserOperationEvidence {
    pub fn action_id(&self) -> &str {
        &self.action_id
    }
    pub fn correlation_id(&self) -> &str {
        &self.correlation_id
    }
    pub fn operation(&self) -> &str {
        &self.operation
    }
    pub fn arguments_sha256(&self) -> &str {
        &self.arguments_sha256
    }
    pub fn consumer(&self) -> &str {
        &self.consumer
    }
    pub fn adapter(&self) -> &str {
        &self.adapter
    }
    pub fn binding(&self) -> &BrowserBinding {
        &self.binding
    }
    pub fn revision(&self) -> &str {
        &self.revision
    }
    pub fn code_generation(&self) -> u64 {
        self.code_generation
    }
    pub fn delegation_generation(&self) -> u64 {
        self.delegation_generation
    }
    pub fn grant_epoch(&self) -> u64 {
        self.grant_epoch
    }
    pub fn prepared_at(&self) -> u64 {
        self.prepared_at
    }
    pub fn terminal_at(&self) -> u64 {
        self.terminal_at
    }
    pub fn accepted(&self) -> bool {
        self.accepted
    }
    pub fn status(&self) -> &str {
        &self.status
    }
    pub fn tab_id(&self) -> Option<u64> {
        self.tab_id
    }
    pub fn nav_seq(&self) -> Option<u64> {
        self.nav_seq
    }
    pub fn policy_outcome(&self) -> BrowserPolicyOutcome {
        self.policy
    }
    /// Original request joins must compare full IDs/correlation and canonical
    /// argument digest. This check alone does not prove a work-tuple association.
    pub fn matches_request(&self, id: &str, correlation: &str, args_sha256: &str) -> bool {
        self.action_id == id
            && self.correlation_id == correlation
            && self.arguments_sha256 == args_sha256
    }
    pub fn permits_success(&self) -> bool {
        false
    }
}

/// Freshly check independent grants on the two actual links. The router identity
/// and both epochs must be retained by the caller at admission, not rediscovered.
/// A successful check is only a snapshot, never a publication or execution lease.
pub fn check_browser_grants(
    registration: &BrowserRegistration,
    router: &SurfaceSession,
    router_surface: &str,
    router_epoch: u64,
    browser: &SurfaceSession,
    browser_epoch: u64,
    now: u64,
) -> Result<()> {
    let b = registration.binding();
    if !b.valid()
        || router_surface == b.browser_adapter
        || router.surface() != router_surface
        || browser.surface() != b.browser_adapter
        || router_epoch == 0
        || browser_epoch == 0
        || router.grant_epoch() != router_epoch
        || browser.grant_epoch() != browser_epoch
    {
        return Err("permission_denied: browser binding or epoch mismatch".into());
    }
    for (session, op, direction, pin) in [
        (router, "intent.assign", "event", &b.intent_catalog_sha256),
        (
            router,
            "intent.complete",
            "action",
            &b.intent_catalog_sha256,
        ),
        (browser, "browser.open", "action", &b.browser_catalog_sha256),
        (browser, "browser.keep", "action", &b.browser_catalog_sha256),
        (
            browser,
            "browser.stopped",
            "event",
            &b.browser_catalog_sha256,
        ),
    ] {
        if session.catalog().operation_pin(op) != Some(pin.as_str()) {
            return Err("unavailable: browser catalog pin mismatch".into());
        }
        session.authorize(&b.browser_executor, op, direction, now)?;
    }
    Ok(())
}

/// No installed private browser transport has been qualified by this runtime.
/// Do not substitute a caller boolean, catalog, synthetic test or grant for it.
/// Call before reserving/dispatching any browser work.
pub fn require_browser_private_transport() -> Result<()> {
    Err("unavailable: private browser execution boundary not installed".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn browser_proof_private_transport_is_fail_closed() {
        assert!(
            require_browser_private_transport()
                .unwrap_err()
                .starts_with("unavailable:")
        );
    }
    #[test]
    fn browser_proof_grants_cannot_be_supplied_by_a_binding() {
        let b = BrowserBinding {
            role: "browser-work/v1".into(),
            browser_executor: format!("coglet:{}", "a".repeat(64)),
            wasm_sha256: "b".repeat(64),
            browser_adapter: format!("surface:{}", "c".repeat(64)),
            intent_catalog_sha256: coglet_types::browser_work::INTENT_PIN.into(),
            browser_catalog_sha256: coglet_types::browser_work::BROWSER_PIN.into(),
            generation: 1,
        };
        let r = BrowserRegistration {
            binding: b.clone(),
            revision: "d".repeat(64),
            code_generation: 1,
            delegation_generation: 1,
            history_digest: "e".repeat(64),
            router: "test".into(),
            device: "test".into(),
        };
        let router_id = format!("surface:{}", "f".repeat(64));
        let router = SurfaceSession::new(
            crate::SurfaceBinding::new(router_id.clone(), vec![b.browser_executor.clone()])
                .unwrap(),
        );
        let browser = SurfaceSession::new(
            crate::SurfaceBinding::new(b.browser_adapter, vec![b.browser_executor]).unwrap(),
        );
        assert!(check_browser_grants(&r, &router, &router_id, 1, &browser, 1, 0).is_err());
    }
}
