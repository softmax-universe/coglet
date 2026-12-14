//! Read-only, host-side browser readiness. This is not task admission or consent.
//!
//! Callers can sample dependencies before a task exists. The injected probe owns
//! authentication; neither credentials nor provider response bodies cross this API.
//! No network, task dispatch, grant mutation, or frozen wire contract lives here.

use std::time::Duration;

/// Authenticated observations are reusable for strictly less than five seconds.
/// Callers supply monotonic elapsed time, so fixtures need no sleeps or network.
pub const AUTHENTICATED_PROBE_TTL: Duration = Duration::from_secs(5);

/// Public configuration label, never a URL, credential, or provider error body.
/// The host must choose a non-secret label (for example `primary-inference`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InferenceRoute(String);

impl InferenceRoute {
    /// Restrict labels to a bounded identifier, excluding URL/query/header syntax.
    /// Validation cannot establish that an identifier is non-secret: the host is
    /// responsible for supplying a public configuration name, not a key.
    pub fn new(label: &str) -> Option<Self> {
        if label.is_empty()
            || label.len() > 64
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return None;
        }
        Some(Self(label.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DependencyStatus {
    Ready,
    Missing,
}

/// Current observations from the existing host/extension/grant owners.
/// A present origin grant is only a health hint, never execution authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrowserDependencies {
    pub native_host: DependencyStatus,
    pub extension: DependencyStatus,
    pub origin_grant: DependencyStatus,
}

/// Deliberately typed: provider diagnostics and credentials cannot be returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthenticatedProbeResult {
    Authenticated,
    CredentialRejected,
    Unavailable,
}

/// Implemented by the trusted host's authenticated, cheap route probe.
/// Implementations must actually authenticate, not just test process liveness.
/// The implementation owns secrets privately; the health layer receives only a
/// public route label and a classified result. Tests inject offline fixtures.
pub trait AuthenticatedRouteProbe {
    fn probe(&mut self, route: &InferenceRoute) -> AuthenticatedProbeResult;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InferenceObservation {
    route: InferenceRoute,
    credential_revision: u64,
    checked_at: Duration,
    result: AuthenticatedProbeResult,
}

impl InferenceObservation {
    fn is_fresh(&self, now: Duration) -> bool {
        now.checked_sub(self.checked_at)
            .is_some_and(|age| age < AUTHENTICATED_PROBE_TTL)
    }
}

/// One-entry, short-TTL cache; successes and failures expire identically.
/// A route switch or credential revision change always forces authentication.
/// The host must advance the revision on local credential/config changes and
/// invalidate on known revocation. Remote revocation can be hidden at most for
/// the TTL; this advisory status never replaces authentication at actual use.
#[derive(Default)]
pub struct AuthenticatedProbeCache {
    observation: Option<InferenceObservation>,
}

impl AuthenticatedProbeCache {
    pub fn invalidate(&mut self) {
        self.observation = None;
    }

    pub fn observe(
        &mut self,
        route: &InferenceRoute,
        credential_revision: u64,
        now: Duration,
        probe: &mut impl AuthenticatedRouteProbe,
    ) -> InferenceObservation {
        if let Some(cached) = &self.observation
            && cached.route == *route
            && cached.credential_revision == credential_revision
            && cached.is_fresh(now)
        {
            return cached.clone();
        }
        let observation = InferenceObservation {
            route: route.clone(),
            credential_revision,
            checked_at: now,
            result: probe.probe(route),
        };
        self.observation = Some(observation.clone());
        observation
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InferenceRouteStatus {
    Authenticated,
    CredentialRejected,
    Unavailable,
    /// Absent, expired, clock-regressed, or for another route/revision.
    Unchecked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserHealthStatus {
    Ready,
    Degraded,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserHealthReport {
    pub status: BrowserHealthStatus,
    pub dependencies: BrowserDependencies,
    pub inference_route: InferenceRoute,
    pub inference_status: InferenceRouteStatus,
}

/// Pure aggregation of current dependencies and a bounded authenticated sample.
/// Does not probe, start tasks, or grant permission. The requested route and
/// revision are checked again so a retained observation cannot imply readiness
/// for changed configuration. Missing/stale inference is degraded, not healthy.
pub fn browser_health(
    dependencies: BrowserDependencies,
    route: &InferenceRoute,
    credential_revision: u64,
    now: Duration,
    observation: Option<&InferenceObservation>,
) -> BrowserHealthReport {
    let inference_status = match observation.filter(|sample| {
        sample.route == *route
            && sample.credential_revision == credential_revision
            && sample.is_fresh(now)
    }) {
        Some(sample) => match sample.result {
            AuthenticatedProbeResult::Authenticated => InferenceRouteStatus::Authenticated,
            AuthenticatedProbeResult::CredentialRejected => {
                InferenceRouteStatus::CredentialRejected
            }
            AuthenticatedProbeResult::Unavailable => InferenceRouteStatus::Unavailable,
        },
        None => InferenceRouteStatus::Unchecked,
    };
    let ready = dependencies.native_host == DependencyStatus::Ready
        && dependencies.extension == DependencyStatus::Ready
        && dependencies.origin_grant == DependencyStatus::Ready
        && inference_status == InferenceRouteStatus::Authenticated;
    BrowserHealthReport {
        status: if ready {
            BrowserHealthStatus::Ready
        } else {
            BrowserHealthStatus::Degraded
        },
        dependencies,
        inference_route: route.clone(),
        inference_status,
    }
}
