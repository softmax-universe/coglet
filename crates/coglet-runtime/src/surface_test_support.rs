//! Shared session fixtures for runtime and relocated Hub integration tests.
use super::*;

#[cfg(all(any(test, feature = "integration-test-support"), feature = "device"))]
pub(crate) fn work_admission_test_session(source: &str, target: &str, now: u64) -> SurfaceSession {
    let mut session = browser_grant_tests::session(
        source,
        target,
        include_bytes!("../../../spec/catalogs/intent.catalog.v1.json"),
        "7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346",
        &[("intent.assign", "event")],
    );
    session.grants.get_mut(target).unwrap()["expires"] = json!(u64::MAX);
    session.last_received = now;
    session.runtime_clock = now;
    session.mapping = Some((now, now));
    session
}
#[cfg(all(test, feature = "native-engine", feature = "device"))]
pub(crate) fn work_native_test_session(source: &str, target: &str, now: u64) -> SurfaceSession {
    let mut session = browser_grant_tests::session(
        source,
        target,
        include_bytes!("../../../spec/catalogs/intent.catalog.v1.json"),
        "7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346",
        &[("intent.assign", "event"), ("intent.complete", "action")],
    );
    session.grants.get_mut(target).unwrap()["expires"] = json!(u64::MAX);
    session.last_received = now;
    session.runtime_clock = now;
    session.mapping = Some((now, now));
    session
}
#[cfg(all(any(test, feature = "integration-test-support"), feature = "device"))]
pub(crate) fn work_admission_test_attach(
    mut session: SurfaceSession,
    service: std::sync::Arc<std::sync::Mutex<crate::RuntimeService>>,
) -> SurfaceSession {
    session.service = Some(service);
    #[cfg(unix)]
    {
        session.attachment = Some(std::sync::Arc::new(()));
    }
    session
}
