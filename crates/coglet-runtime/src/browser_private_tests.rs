//! Uses the existing installed-runtime fixture; no deployment identities.
use super::*;

#[test]
fn browser_private_execution_absent_is_denied_despite_containment_and_grants() {
    let mut f = Fixture::new();
    f.service
        .install_browser_work_boundary(&f.registration)
        .unwrap();
    assert!(
        f.service
            .browser_execution_readiness(&f.registration, &f.router, &f.browser, 110)
            .is_ok()
    );
    assert_eq!(
        f.service
            .admit_browser_work(&f.registration, &f.router, &f.browser, &f.assign, 110)
            .unwrap_err(),
        "permission_denied"
    );
    assert!(
        f.service
            .browser_assignment_receipt(&"1".repeat(32))
            .is_err()
    );
    f.approve();
    f.service
        .admit_browser_work(&f.registration, &f.router, &f.browser, &f.assign, 110)
        .unwrap();
}

#[test]
fn browser_private_execution_exact_original_tuple_and_origin_only() {
    for field in [
        "request", "owner", "executor", "turn", "call", "epoch", "deadline", "text",
    ] {
        let mut f = Fixture::new();
        f.service
            .install_browser_work_boundary(&f.registration)
            .unwrap();
        f.approve();
        let mut wrong = f.assign.clone();
        wrong["payload"][field] = match field {
            "owner" | "executor" => json!(format!("coglet:{}", "9".repeat(64))),
            "epoch" => json!(2),
            "deadline" => json!(999_999),
            "text" => json!("open https://example.com/different"),
            _ => json!("9".repeat(32)),
        };
        assert!(
            f.service
                .admit_browser_work(&f.registration, &f.router, &f.browser, &wrong, 110)
                .is_err(),
            "{field}"
        );
        f.service
            .admit_browser_work(&f.registration, &f.router, &f.browser, &f.assign, 110)
            .unwrap();
    }
}

#[test]
fn browser_private_execution_revoke_between_pending_and_real_socket_write() {
    use std::{
        io::{Read, Write},
        os::unix::net::UnixStream,
        task::Poll,
    };
    let mut f = Fixture::new();
    f.admit();
    let mut attempt = f.dispatch("4", 120).unwrap();
    let (mut writer, mut reader) = UnixStream::pair().unwrap();
    writer.set_nonblocking(true).unwrap();
    reader.set_nonblocking(true).unwrap();
    assert!(
        f.service
            .poll_browser_work_dispatch(
                &f.registration,
                &f.router,
                &f.browser,
                &mut attempt,
                121,
                |bytes| { Poll::Ready(writer.write(&bytes[..1])) }
            )
            .unwrap()
            .is_ready()
    );
    assert!(
        f.service
            .poll_browser_work_dispatch(
                &f.registration,
                &f.router,
                &f.browser,
                &mut attempt,
                122,
                |_| Poll::Pending
            )
            .unwrap()
            .is_pending()
    );
    f.service
        .revoke_browser_private_execution(&"1".repeat(32))
        .unwrap();
    assert!(
        f.service
            .poll_browser_work_dispatch(
                &f.registration,
                &f.router,
                &f.browser,
                &mut attempt,
                123,
                |_| panic!("revocation must fence before next actual write")
            )
            .is_err()
    );
    let mut bytes = [0; 16];
    assert_eq!(reader.read(&mut bytes).unwrap(), 1);
    assert_eq!(
        reader.read(&mut bytes).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert!(attempt.finished());
    assert!(
        f.service
            .browser_assignment_receipt(&"1".repeat(32))
            .is_ok(),
        "immutable local receipt survives"
    );
}

#[test]
fn browser_private_execution_revoked_consent_cannot_be_resurrected() {
    let mut f = Fixture::new();
    f.service
        .install_browser_work_boundary(&f.registration)
        .unwrap();
    f.approve();
    f.service
        .revoke_browser_private_execution(&"1".repeat(32))
        .unwrap();
    assert!(
        f.service
            .provision_browser_private_execution(
                &f.registration,
                &f.router,
                &f.browser,
                &f.assign,
                109
            )
            .is_err()
    );
    assert!(
        f.service
            .admit_browser_work(&f.registration, &f.router, &f.browser, &f.assign, 110)
            .is_err()
    );
    let wal = f.dir.path().join("wal");
    drop(f.service);
    f.service = RuntimeService::open_with_catalog(&wal, &f.setup, 128, f.catalog.clone()).unwrap();
    assert!(f.service.state.browser_custody.private_execution[&"1".repeat(32)].revoked);
}

#[test]
fn browser_private_execution_provision_commit_failure_mints_no_authority() {
    let mut f = Fixture::new();
    f.service
        .install_browser_work_boundary(&f.registration)
        .unwrap();
    let before = serde_json::to_value(&f.service.state).unwrap();
    f.service.store.before_commit = Some(Box::new(|| {
        panic!("injected browser authority WAL failure")
    }));
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f.approve())).is_err());
    assert_eq!(serde_json::to_value(&f.service.state).unwrap(), before);
    assert_eq!(f.service.store.state().unwrap(), &before);
    f.service.store.before_commit = None;
    assert!(
        f.service
            .admit_browser_work(&f.registration, &f.router, &f.browser, &f.assign, 110)
            .is_err()
    );
    f.approve();
    f.service
        .admit_browser_work(&f.registration, &f.router, &f.browser, &f.assign, 110)
        .unwrap();
}
