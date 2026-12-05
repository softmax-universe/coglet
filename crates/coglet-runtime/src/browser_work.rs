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
    // Registration authentication exists only in the device producer profile.
    #[cfg_attr(not(feature = "device"), allow(dead_code))]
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

/// Immutable admission-time metadata, stored only in the existing runtime WAL.
/// No public deserializer can mint a registration or authenticated evidence.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RegistrationPin {
    pub binding: BrowserBinding,
    pub revision: String,
    pub code_generation: u64,
    pub delegation_generation: u64,
    pub history_digest: String,
    pub router: String,
    pub device: String,
}
impl BrowserRegistration {
    #[cfg(any(feature = "device", test))]
    pub(crate) fn pin(&self) -> RegistrationPin {
        RegistrationPin {
            binding: self.binding.clone(),
            revision: self.revision.clone(),
            code_generation: self.code_generation,
            delegation_generation: self.delegation_generation,
            history_digest: self.history_digest.clone(),
            router: self.router.clone(),
            device: self.device.clone(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BrowserConfig {
    pub binding: BrowserBinding,
    pub router_source: String,
    pub owner: String,
    pub origins: Vec<String>,
}
impl BrowserConfig {
    pub(crate) fn permits(&self, url: &str) -> bool {
        if !url.is_ascii()
            || url.len() > 2048
            || url.bytes().any(|b| b <= 0x20 || b == 0x7f || b == b'\\')
        {
            return false;
        }
        let Some(rest) = url.strip_prefix("https://") else {
            return false;
        };
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        coglet_types::browser_work::command_url(&format!("open https://{host}/")).is_some()
            && self.origins.iter().any(|o| o == &format!("https://{host}"))
    }
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BrowserAdmission {
    pub registration: RegistrationPin,
    pub config: BrowserConfig,
    pub request: serde_json::Value,
    pub request_digest: String,
    pub correlation: String,
    pub router_epoch: u64,
    pub browser_epoch: u64,
    pub admitted_at: u64,
    pub open: Option<String>,
    pub keep: Option<String>,
    pub fenced: bool,
    /// Absent on historical WALs: old custody cannot be promoted to a receiver ack.
    #[serde(default)]
    pub assignment_receipt: Option<AssignmentReceiptData>,
}
/// Metadata-only receiver admission tombstone. It proves one atomic runtime WAL
/// admission, not browser entry, external success, or continuing authority.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AssignmentReceiptData {
    pub tuple: serde_json::Value,
    pub request_digest: String,
    pub correlation: String,
    pub event_sha256: String,
    pub source: String,
    pub grant_epoch: u64,
    pub registration: RegistrationPin,
}
/// Runtime-minted observation; cannot be deserialized or constructed by a caller.
/// Historical lookup never enqueues an event or restores execution/disclosure.
#[derive(Debug, serde::Serialize)]
pub struct BrowserAssignmentReceipt {
    pub(crate) tuple: serde_json::Value,
    pub(crate) request_digest: String,
    pub(crate) correlation: String,
    pub(crate) event_sha256: String,
    pub(crate) source: String,
    pub(crate) grant_epoch: u64,
    pub(crate) registration: RegistrationPin,
}
impl BrowserAssignmentReceipt {
    pub fn tuple(&self) -> &serde_json::Value {
        &self.tuple
    }
    pub fn request_digest(&self) -> &str {
        &self.request_digest
    }
    pub fn correlation(&self) -> &str {
        &self.correlation
    }
    pub fn event_sha256(&self) -> &str {
        &self.event_sha256
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn grant_epoch(&self) -> u64 {
        self.grant_epoch
    }
    pub fn binding(&self) -> &BrowserBinding {
        &self.registration.binding
    }
    pub fn revision(&self) -> &str {
        &self.registration.revision
    }
    pub fn code_generation(&self) -> u64 {
        self.registration.code_generation
    }
    pub fn delegation_generation(&self) -> u64 {
        self.registration.delegation_generation
    }
    pub fn router(&self) -> &str {
        &self.registration.router
    }
    pub fn device(&self) -> &str {
        &self.registration.device
    }
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BrowserOriginPin {
    pub binding: BrowserBinding,
    pub config_sha256: String,
    pub speech_source: String,
    pub speech_epoch: u64,
    pub router_epoch: u64,
}
/// Writer-bound original result cursor. No bytes, clone or deserialization API.
#[cfg(feature = "device")]
pub struct BrowserResultAttempt(pub(crate) BrowserDispatchAttempt);

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BrowserCustody {
    /// Origin runtime report admission tombstones, bounded independently from
    /// the executor ledger. No raw report/request/browser payload is retained.
    #[serde(default)]
    pub reports: std::collections::BTreeMap<String, ReportReceiptData>,
    /// Restart/lifecycle publication fences, separate from immutable receipts.
    #[serde(default)]
    pub retired_reports: std::collections::BTreeSet<String>,
    /// Retirement of calls still inside the sole unresolved guest attempt.
    /// Bounded by that immutable input batch; transferred to request IDs when
    /// the authenticated observation is reconciled. No request text is retained.
    #[serde(default)]
    pub retired_origin_attempt_calls: std::collections::BTreeSet<String>,
    /// Pre-publication refusal of a success action. No result payload; at most
    /// one fixed public permission failure may replace that NEVER-started action.
    #[serde(default)]
    pub denied_results: std::collections::BTreeMap<String, String>,
    /// Sticky refusal of unqualified debug/history/trace exports. Not an export grant.
    pub contained: bool,
    #[serde(default)]
    pub pin: Option<RegistrationPin>,
    #[serde(default)]
    pub config_sha256: Option<String>,
    pub work: std::collections::BTreeMap<String, BrowserAdmission>,
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReportReceiptData {
    pub tuple: serde_json::Value,
    pub request_digest: String,
    pub request_action: String,
    pub correlation: String,
    pub report_sha256: String,
    pub event_sha256: String,
    pub source: String,
    pub grant_epoch: u64,
    pub receiver: String,
    pub receiver_revision: String,
    pub receiver_code_generation: u64,
    pub receiver_wasm_sha256: String,
    pub binding: BrowserBinding,
}
/// Runtime-minted report receiver admission only; no public constructor or
/// deserializer, and no provider-result/external-effect acknowledgement.
#[derive(serde::Serialize)]
#[serde(transparent)]
pub struct BrowserReportReceipt(pub(crate) ReportReceiptData);
/// One non-reconstructible original transport attempt. No public bytes, clone,
/// serialization or reopen recovery: a lost attempt is unknown, never resend.
#[cfg(feature = "device")]
pub struct BrowserDispatchAttempt {
    pub(crate) instance: String,
    pub(crate) request: String,
    pub(crate) action: String,
    pub(crate) bytes: Vec<u8>,
    pub(crate) written: usize,
    pub(crate) abandoned: bool,
}
#[cfg(feature = "device")]
impl BrowserDispatchAttempt {
    pub fn request(&self) -> &str {
        &self.request
    }
    pub fn action(&self) -> &str {
        &self.action
    }
    /// Retired cursor only (fully written OR abandoned), never an adapter receipt
    /// or successful effect/completion claim.
    pub fn finished(&self) -> bool {
        self.abandoned || self.written == self.bytes.len()
    }
}
/// Snapshot of actual installed code and current independent sessions, not a lease.
/// Obtain it inside the original WorkRouter Store writer before releasing work.
#[derive(Debug)]
pub struct BrowserExecutionReadiness {
    pub(crate) pin: RegistrationPin,
    pub(crate) sampled_at: u64,
    pub(crate) request: Option<String>,
}
impl BrowserExecutionReadiness {
    /// Present only after checking the original request-specific live fence.
    pub fn request(&self) -> Option<&str> {
        self.request.as_deref()
    }
    pub fn binding(&self) -> &BrowserBinding {
        &self.pin.binding
    }
    pub fn revision(&self) -> &str {
        &self.pin.revision
    }
    pub fn code_generation(&self) -> u64 {
        self.pin.code_generation
    }
    pub fn delegation_generation(&self) -> u64 {
        self.pin.delegation_generation
    }
    pub fn sampled_at(&self) -> u64 {
        self.sampled_at
    }
    pub fn router(&self) -> &str {
        &self.pin.router
    }
    pub fn device(&self) -> &str {
        &self.pin.device
    }
}
/// The existing browser receipt schema does not attest redirect-policy checks.
/// In particular, a successful snapshot is NOT an authenticated policy decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum BrowserPolicyOutcome {
    Unattested,
    /// Authenticated success from the pinned adapter, whose reviewed contract
    /// enforces redirect policy at every hop; additionally checked against the
    /// original trusted HTTPS origin set. Not inferred from guest page content.
    AllowedByAuthenticatedAdapter,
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
        self.accepted
            && self.status == "succeeded"
            && self.policy == BrowserPolicyOutcome::AllowedByAuthenticatedAdapter
    }
}
/// Opaque joined local receipt projection. Never accepted from guest or wire JSON.
/// Request text stays in the original protected admission; serialized joins contain
/// its digest and tuple only, not page material or browser URLs.
#[derive(Debug, serde::Serialize)]
pub struct BrowserJoinedEvidence {
    #[serde(skip_serializing)]
    pub(crate) request: serde_json::Value,
    pub(crate) tuple: serde_json::Value,
    pub(crate) request_digest: String,
    pub(crate) correlation_id: String,
    pub(crate) binding: BrowserBinding,
    pub(crate) revision: String,
    pub(crate) code_generation: u64,
    pub(crate) delegation_generation: u64,
    pub(crate) open: BrowserOperationEvidence,
    pub(crate) keep: BrowserOperationEvidence,
}
impl BrowserJoinedEvidence {
    pub fn request(&self) -> &serde_json::Value {
        &self.request
    }
    pub fn request_digest(&self) -> &str {
        &self.request_digest
    }
    pub fn correlation_id(&self) -> &str {
        &self.correlation_id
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
    pub fn open(&self) -> &BrowserOperationEvidence {
        &self.open
    }
    pub fn keep(&self) -> &BrowserOperationEvidence {
        &self.keep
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

/// Callers without an actual protected runtime context remain unavailable.
/// The explicit local custody path instead checks installed code, containment
/// and real sessions with `RuntimeService::browser_execution_readiness`.
/// This compatibility refusal is never a transport/disclosure authority.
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
