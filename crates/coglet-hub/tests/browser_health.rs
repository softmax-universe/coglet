use coglet_hub::browser_health::*;
use std::time::Duration;

fn route() -> InferenceRoute {
    InferenceRoute::new("primary-inference").unwrap()
}

fn connected() -> BrowserDependencies {
    BrowserDependencies {
        native_host: DependencyStatus::Ready,
        extension: DependencyStatus::Ready,
        origin_grant: DependencyStatus::Ready,
    }
}

struct FixtureProbe {
    result: AuthenticatedProbeResult,
    calls: usize,
    // Private provider state never crosses the probe's typed return boundary.
    credential: &'static str,
}

impl FixtureProbe {
    fn new(result: AuthenticatedProbeResult) -> Self {
        Self {
            result,
            calls: 0,
            credential: "fixture-secret-DO-NOT-REPORT",
        }
    }
}

impl AuthenticatedRouteProbe for FixtureProbe {
    fn probe(&mut self, route: &InferenceRoute) -> AuthenticatedProbeResult {
        assert!(!route.as_str().contains(self.credential));
        self.calls += 1;
        self.result
    }
}

#[test]
fn browser_health_revoked_credential_degraded_before_task() {
    // This fixture has no task/session/dispatch API: health is sampled at idle.
    let mut probe = FixtureProbe::new(AuthenticatedProbeResult::Authenticated);
    let mut cache = AuthenticatedProbeCache::default();
    let route = route();
    let initial = cache.observe(&route, 1, Duration::ZERO, &mut probe);
    assert_eq!(
        browser_health(connected(), &route, 1, Duration::ZERO, Some(&initial)).status,
        BrowserHealthStatus::Ready
    );

    // A remote revocation is found by the next TTL refresh, before any task.
    probe.result = AuthenticatedProbeResult::CredentialRejected;
    let sample = cache.observe(&route, 1, AUTHENTICATED_PROBE_TTL, &mut probe);
    let report = browser_health(
        connected(),
        &route,
        1,
        AUTHENTICATED_PROBE_TTL,
        Some(&sample),
    );
    assert_eq!(report.status, BrowserHealthStatus::Degraded);
    assert_eq!(report.dependencies, connected());
    assert_eq!(
        report.inference_status,
        InferenceRouteStatus::CredentialRejected
    );
    assert_eq!(report.inference_route.as_str(), "primary-inference");
    assert_eq!(probe.calls, 2);
    let visible = format!("{report:?}");
    assert!(visible.contains("primary-inference"));
    assert!(visible.contains("CredentialRejected"));
    assert!(!visible.contains(probe.credential));
    assert!(!format!("{sample:?}").contains(probe.credential));
}

#[test]
fn browser_health_requires_every_dependency_and_authenticated_route() {
    let route = route();
    let mut probe = FixtureProbe::new(AuthenticatedProbeResult::Authenticated);
    let sample = AuthenticatedProbeCache::default().observe(&route, 0, Duration::ZERO, &mut probe);
    assert_eq!(
        browser_health(connected(), &route, 0, Duration::ZERO, Some(&sample)).status,
        BrowserHealthStatus::Ready
    );
    for dependency in 0..3 {
        let mut deps = connected();
        match dependency {
            0 => deps.native_host = DependencyStatus::Missing,
            1 => deps.extension = DependencyStatus::Missing,
            _ => deps.origin_grant = DependencyStatus::Missing,
        }
        let report = browser_health(deps, &route, 0, Duration::ZERO, Some(&sample));
        assert_eq!(report.status, BrowserHealthStatus::Degraded);
        assert_eq!(report.dependencies, deps);
        assert_eq!(report.inference_status, InferenceRouteStatus::Authenticated);
    }
    for (result, status) in [
        (
            AuthenticatedProbeResult::CredentialRejected,
            InferenceRouteStatus::CredentialRejected,
        ),
        (
            AuthenticatedProbeResult::Unavailable,
            InferenceRouteStatus::Unavailable,
        ),
    ] {
        probe.result = result;
        let sample =
            AuthenticatedProbeCache::default().observe(&route, 0, Duration::ZERO, &mut probe);
        let report = browser_health(connected(), &route, 0, Duration::ZERO, Some(&sample));
        assert_eq!(report.status, BrowserHealthStatus::Degraded);
        assert_eq!(report.inference_status, status);
    }
    let report = browser_health(connected(), &route, 0, Duration::ZERO, None);
    assert_eq!(report.status, BrowserHealthStatus::Degraded);
    assert_eq!(report.inference_status, InferenceRouteStatus::Unchecked);
}

#[test]
fn browser_health_cache_expires_successes_and_failures_at_exact_ttl() {
    let route = route();
    for result in [
        AuthenticatedProbeResult::Authenticated,
        AuthenticatedProbeResult::CredentialRejected,
        AuthenticatedProbeResult::Unavailable,
    ] {
        let mut probe = FixtureProbe::new(result);
        let mut cache = AuthenticatedProbeCache::default();
        let initial = cache.observe(&route, 0, Duration::ZERO, &mut probe);
        let just_before = AUTHENTICATED_PROBE_TTL - Duration::from_nanos(1);
        assert_eq!(cache.observe(&route, 0, just_before, &mut probe), initial);
        assert_eq!(probe.calls, 1);
        let expired = browser_health(
            connected(),
            &route,
            0,
            AUTHENTICATED_PROBE_TTL,
            Some(&initial),
        );
        assert_eq!(expired.inference_status, InferenceRouteStatus::Unchecked);
        assert_eq!(expired.status, BrowserHealthStatus::Degraded);
        cache.observe(&route, 0, AUTHENTICATED_PROBE_TTL, &mut probe);
        assert_eq!(probe.calls, 2);
    }
}

#[test]
fn browser_health_configuration_change_and_invalidation_force_reprobe() {
    let route = route();
    let other = InferenceRoute::new("fallback").unwrap();
    let mut probe = FixtureProbe::new(AuthenticatedProbeResult::Authenticated);
    let mut cache = AuthenticatedProbeCache::default();
    let sample = cache.observe(&route, 10, Duration::ZERO, &mut probe);
    for (requested_route, revision) in [(&other, 10), (&route, 11)] {
        let report = browser_health(
            connected(),
            requested_route,
            revision,
            Duration::ZERO,
            Some(&sample),
        );
        assert_eq!(report.inference_status, InferenceRouteStatus::Unchecked);
        assert_eq!(report.status, BrowserHealthStatus::Degraded);
    }
    probe.result = AuthenticatedProbeResult::CredentialRejected;
    let changed = cache.observe(&route, 11, Duration::ZERO, &mut probe);
    assert_eq!(probe.calls, 2);
    assert_eq!(
        browser_health(connected(), &route, 11, Duration::ZERO, Some(&changed)).inference_status,
        InferenceRouteStatus::CredentialRejected
    );
    cache.observe(&other, 11, Duration::ZERO, &mut probe);
    assert_eq!(probe.calls, 3);
    cache.invalidate();
    cache.observe(&other, 11, Duration::ZERO, &mut probe);
    assert_eq!(probe.calls, 4);
}

#[test]
fn browser_health_clock_regression_never_reuses_future_observation() {
    let route = route();
    let mut probe = FixtureProbe::new(AuthenticatedProbeResult::Authenticated);
    let mut cache = AuthenticatedProbeCache::default();
    let future = cache.observe(&route, 0, Duration::from_secs(1), &mut probe);
    let report = browser_health(connected(), &route, 0, Duration::ZERO, Some(&future));
    assert_eq!(report.inference_status, InferenceRouteStatus::Unchecked);
    assert_eq!(report.status, BrowserHealthStatus::Degraded);
    cache.observe(&route, 0, Duration::ZERO, &mut probe);
    assert_eq!(probe.calls, 2);
}

#[test]
fn browser_health_route_is_a_bounded_public_label_not_an_endpoint() {
    for invalid in [
        "",
        "https://provider.example?key=secret",
        "Authorization: Bearer secret",
        "route\nsecret",
    ] {
        assert!(InferenceRoute::new(invalid).is_none());
    }
    assert!(InferenceRoute::new(&"x".repeat(65)).is_none());
    assert!(InferenceRoute::new(&"x".repeat(64)).is_some());
}
