//! Synthetic trusted-host grant fixtures, not enrollment or execution proof.
use super::*;
use crate::browser_work::{BrowserBinding, BrowserRegistration, check_browser_grants};
use coglet_types::browser_work::{BROWSER_PIN, INTENT_PIN};
fn registration() -> BrowserRegistration {
    BrowserRegistration {
        binding: BrowserBinding {
            role: "browser-work/v1".into(),
            browser_executor: format!("coglet:{}", "a".repeat(64)),
            wasm_sha256: "b".repeat(64),
            browser_adapter: format!("surface:{}", "c".repeat(64)),
            intent_catalog_sha256: INTENT_PIN.into(),
            browser_catalog_sha256: BROWSER_PIN.into(),
            generation: 1,
        },
        revision: "d".repeat(64),
        code_generation: 1,
        delegation_generation: 1,
        history_digest: "e".repeat(64),
        router: "fixture".into(),
        device: "fixture".into(),
    }
}
pub(crate) fn expires(session: &mut SurfaceSession, owner: &str, deadline: u64) {
    session.grants.get_mut(owner).unwrap()["expires"] = json!(deadline);
}
pub(crate) fn work_session_at(session: &mut SurfaceSession, now: u64) {
    session.runtime_clock = now;
    session.last_received = now;
}
pub(crate) fn work_session_attach(
    session: &mut SurfaceSession,
    service: std::sync::Arc<std::sync::Mutex<crate::RuntimeService>>,
) {
    session.service = Some(service);
}
pub(crate) fn session(
    surface: &str,
    owner: &str,
    raw: &[u8],
    pin: &str,
    operations: &[(&str, &str)],
) -> SurfaceSession {
    let mut s =
        SurfaceSession::new(SurfaceBinding::new(surface.into(), vec![owner.into()]).unwrap());
    s.catalog =
        std::sync::Arc::new(crate::TrustedExtensionCatalog::from_pinned_bytes(raw, pin).unwrap());
    s.negotiated = true;
    s.stopped = false;
    s.mapping = Some((0, 0));
    s.epoch = 1;
    for (op, direction) in operations {
        s.operations
            .insert((*op).into(), BTreeSet::from([(*direction).into()]));
    }
    let resources: Vec<_> = operations
        .iter()
        .flat_map(|(op, _)| s.catalog.resources(op))
        .collect();
    s.grants.insert(owner.into(),json!({"coglet":owner,"operations":operations.iter().map(|(op,_)|op).collect::<Vec<_>>(),"resources":resources,"expires":1_000_000}));
    s
}
#[test]
fn browser_proof_each_independent_grant_and_current_epoch_is_mandatory() {
    let r = registration();
    let b = r.binding();
    let router_id = format!("surface:{}", "f".repeat(64));
    let mut router = session(
        &router_id,
        &b.browser_executor,
        include_bytes!("../../../spec/catalogs/intent.catalog.v2.json"),
        INTENT_PIN,
        &[("intent.assign", "event"), ("intent.complete", "action")],
    );
    let mut browser = session(
        &b.browser_adapter,
        &b.browser_executor,
        include_bytes!("../../../apps/softmax-mac/Resources/Catalogs/browser.catalog.v1.json"),
        BROWSER_PIN,
        &[
            ("browser.open", "action"),
            ("browser.keep", "action"),
            ("browser.stopped", "event"),
        ],
    );
    check_browser_grants(&r, &router, &router_id, 1, &browser, 1, 10).unwrap();
    for op in [
        "intent.assign",
        "intent.complete",
        "browser.open",
        "browser.keep",
        "browser.stopped",
    ] {
        let saved = {
            let s = if op.starts_with("intent.") {
                &mut router
            } else {
                &mut browser
            };
            let saved = s.grants[&b.browser_executor]["operations"].clone();
            s.grants.get_mut(&b.browser_executor).unwrap()["operations"]
                .as_array_mut()
                .unwrap()
                .retain(|x| x != op);
            saved
        };
        let result = check_browser_grants(&r, &router, &router_id, 1, &browser, 1, 10);
        assert!(
            result.is_err(),
            "missing independent grant {op} was accepted"
        );
        if op.starts_with("intent.") {
            router.grants.get_mut(&b.browser_executor).unwrap()["operations"] = saved;
        } else {
            browser.grants.get_mut(&b.browser_executor).unwrap()["operations"] = saved;
        }
    }
    assert!(check_browser_grants(&r, &router, &router_id, 2, &browser, 1, 10).is_err());
    assert!(check_browser_grants(&r, &router, &router_id, 1, &browser, 2, 10).is_err());
    assert!(check_browser_grants(&r, &router, &router_id, 1, &browser, 1, 1_000_000).is_err());
    browser.stopped = true;
    assert!(check_browser_grants(&r, &router, &router_id, 1, &browser, 1, 10).is_err());
}
