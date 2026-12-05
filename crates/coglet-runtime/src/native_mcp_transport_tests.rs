//! Named AF_UNIX listener tests using the private connector validator seam.
use super::*;
use crate::{
    SurfaceBinding,
    socket::{
        NativeMcpAdapterSession,
        outbound_tests::{C, Fixture as RuntimeFixture, READ, S},
    },
};
use serde_json::{Value, json};
use std::io::Write;

const MCP_OPERATIONS: &[&str] = &["mcp.accounts"];
const TEST_TIMEOUT: Duration = Duration::from_secs(4);

fn wait_until(cutoff: Instant) {
    std::thread::sleep(cutoff.saturating_duration_since(Instant::now()));
}

fn mcp_binding() -> SurfaceBinding {
    SurfaceBinding::new(S.into(), vec![C.into()]).unwrap()
}

fn approve(lifetime: Duration) -> (NativeMcpApproval, NativeMcpRevoker) {
    NativeMcpApproval::from_trusted_supervisor(mcp_binding(), MCP_OPERATIONS, lifetime).unwrap()
}

fn connect_fixture(fixture: &Fixture, approval: NativeMcpApproval) -> Result<NativeMcpConnection> {
    connect_native_validated(
        &fixture.path(),
        &[0xAB; 32],
        &fixture.policy,
        approval,
        TEST_TIMEOUT,
        |_, _| Ok(()),
    )
}

fn token_peer(fixture: &Fixture) -> UnixStream {
    let (mut peer, _) = fixture.listener.accept().unwrap();
    peer.set_read_timeout(Some(TEST_TIMEOUT)).unwrap();
    let mut token = [0; 32];
    peer.read_exact(&mut token).unwrap();
    assert_eq!(token, [0xAB; 32]);
    peer
}

fn write_frame(peer: &mut UnixStream, kind: &str, body: Value) {
    let bytes = crate::cbor(&json!({"type":kind,"body":body})).unwrap();
    peer.write_all(&(bytes.len() as u32).to_be_bytes()).unwrap();
    peer.write_all(&bytes).unwrap();
}

fn read_frame(peer: &mut UnixStream) -> Value {
    let mut size = [0; 4];
    peer.read_exact(&mut size).unwrap();
    let size = u32::from_be_bytes(size) as usize;
    assert!((1..=crate::SURFACE_MAX_FRAME).contains(&size));
    let mut bytes = vec![0; size];
    peer.read_exact(&mut bytes).unwrap();
    coglet_types::decode_profile(&bytes)
        .unwrap()
        .deserialized()
        .unwrap()
}

fn write_hello(peer: &mut UnixStream) {
    write_frame(
        peer,
        "hello",
        json!({"surface":S,"offer":{"versions":["0.1","0.2"]},"clock":1000,"correlation_id":"1".repeat(32)}),
    );
}

fn write_capabilities(peer: &mut UnixStream) {
    write_frame(
        peer,
        "capabilities",
        json!({"revision":1,"clock":1000,"entries":[
            {"name":"mcp.bridge","events":["mcp.catalog_changed"],"reads":["mcp.accounts","mcp.catalog"],"actions":["mcp.call"],"exclusive":[],
             "schemas":{"mcp.accounts":"https://softmax.com/schemas/mcp/v1#mcp-accounts-result",
                        "mcp.catalog":"https://softmax.com/schemas/mcp/v1#mcp-catalog-result",
                        "mcp.call":"https://softmax.com/schemas/mcp/v1#mcp-call",
                        "mcp.catalog_changed":"https://softmax.com/schemas/mcp/v1#mcp-catalog-changed"}},
            {"name":"mcp.write","events":[],"reads":[],"actions":["mcp.write_call"],"exclusive":[],
             "schemas":{"mcp.write_call":"https://softmax.com/schemas/mcp/v1#mcp-write-call"}}
        ],"correlation_id":"2".repeat(32)}),
    );
}

#[test]
fn app_native_connector_rejects_bad_custody_and_wrong_signer() {
    let f = Fixture::new();
    let (approval, _) = approve(TEST_TIMEOUT);
    let result = connect_native_mcp(
        &MCPProcessCustody { pid: 0 },
        &f.path(),
        &[1; 32],
        &f.policy,
        approval,
        TEST_TIMEOUT,
    );
    assert!(matches!(result, Err(e) if e == "MCP process custody belongs to another process"));
    f.listener.set_nonblocking(true).unwrap();
    assert!(matches!(f.listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
    f.listener.set_nonblocking(false).unwrap();

    let (approval, _) = approve(TEST_TIMEOUT);
    // Run the production validator via the existing private connector seam.
    // This process is not SoftmaxMCPHost and cannot install bootstrap custody.
    let result = connect_native_validated(
        &f.path(),
        &[1; 32],
        &f.policy,
        approval,
        TEST_TIMEOUT,
        native_validate,
    );
    assert!(result.is_err());
    f.assert_no_bytes();
}

#[test]
fn app_native_expiry_during_validation_prevents_token() {
    let f = Fixture::new();
    let (approval, _) = approve(Duration::from_millis(500));
    let cutoff = approval.authority().cutoff();
    let result = connect_native_validated(
        &f.path(),
        &[1; 32],
        &f.policy,
        approval,
        TEST_TIMEOUT,
        |_, _| {
            wait_until(cutoff);
            Ok(())
        },
    );
    assert!(matches!(result, Err(e) if e == "MCP bearer publication refused"));
    f.assert_no_bytes();
}

#[test]
fn app_native_revocation_during_validation_prevents_token() {
    let f = Fixture::new();
    let (approval, revoker) = approve(TEST_TIMEOUT);
    let result = connect_native_validated(
        &f.path(),
        &[1; 32],
        &f.policy,
        approval,
        TEST_TIMEOUT,
        |_, _| {
            revoker.revoke();
            Ok(())
        },
    );
    assert!(matches!(result, Err(e) if e == "MCP bearer publication refused"));
    f.assert_no_bytes();
}

#[test]
fn app_native_outbound_refuses_binding_or_operation_mismatch_before_service() {
    let r = RuntimeFixture::with_mcp(true);
    let _held = r.service.lock().unwrap();
    for (binding, operations) in [
        (
            SurfaceBinding::new(C.replace("coglet:", "surface:"), vec![C.into()]).unwrap(),
            MCP_OPERATIONS,
        ),
        (
            SurfaceBinding::new(S.into(), vec![S.replace("surface:", "coglet:")]).unwrap(),
            MCP_OPERATIONS,
        ),
        (mcp_binding(), &["mcp.catalog"][..]),
    ] {
        let f = Fixture::new();
        let (approval, _) = approve(TEST_TIMEOUT);
        let connection = connect_fixture(&f, approval).unwrap();
        let mut peer = token_peer(&f);
        let result = NativeMcpAdapterSession::from_connection(
            connection,
            binding,
            operations,
            r.service.clone(),
        );
        assert!(
            matches!(result, Err(e) if e == "native MCP approval binding or operations mismatch")
        );
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    }
}

#[test]
fn app_native_outbound_requires_provisioned_service_catalog() {
    let r = RuntimeFixture::without_mcp_catalog();
    let f = Fixture::new();
    let (approval, _) = approve(TEST_TIMEOUT);
    let connection = connect_fixture(&f, approval).unwrap();
    let mut peer = token_peer(&f);
    let result = NativeMcpAdapterSession::from_connection(
        connection,
        mcp_binding(),
        MCP_OPERATIONS,
        r.service.clone(),
    );
    assert!(matches!(result, Err(e) if e == "unsupported operation"));
    assert_eq!(peer.read(&mut [0]).unwrap(), 0);
}

#[test]
fn app_native_setup_cannot_renew_cutoff() {
    let r = RuntimeFixture::with_mcp(true);
    let f = Fixture::new();
    let (approval, _) = approve(Duration::from_millis(500));
    let cutoff = approval.authority().cutoff();
    let connection = connect_fixture(&f, approval).unwrap();
    let mut peer = token_peer(&f);
    r.service
        .lock()
        .unwrap()
        .test_set_clock_sample(std::sync::Arc::new(move || {
            wait_until(cutoff);
            Ok(("outbound-test-boot".into(), 100))
        }));
    let result = NativeMcpAdapterSession::from_connection(
        connection,
        mcp_binding(),
        MCP_OPERATIONS,
        r.service.clone(),
    );
    assert!(matches!(result, Err(e) if e == "native MCP approval expired"));
    assert_eq!(peer.read(&mut [0]).unwrap(), 0);
}

#[test]
fn app_native_run_cannot_renew_cutoff_or_reply_to_buffered_hello() {
    let r = RuntimeFixture::with_mcp(true);
    let f = Fixture::new();
    let (approval, _) = approve(Duration::from_millis(500));
    let cutoff = approval.authority().cutoff();
    let connection = connect_fixture(&f, approval).unwrap();
    let mut peer = token_peer(&f);
    let (driver, _stop) = NativeMcpAdapterSession::from_connection(
        connection,
        mcp_binding(),
        MCP_OPERATIONS,
        r.service.clone(),
    )
    .unwrap();
    write_hello(&mut peer);
    wait_until(cutoff);
    assert_eq!(driver.run(), Err("native MCP approval expired".into()));
    // The unread hello can cause ECONNRESET on close depending on the kernel.
    match peer.read(&mut [0]) {
        Ok(0) => (),
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => (),
        other => panic!("expected close with no frame bytes, got {other:?}"),
    }
}

#[test]
fn app_native_selected_read_uses_durable_service_with_managed_gate_closed() {
    let r = RuntimeFixture::with_mcp(true);
    let f = Fixture::new();
    let (approval, _) = approve(TEST_TIMEOUT);
    let connection = connect_fixture(&f, approval).unwrap();
    let mut peer = token_peer(&f);
    let (driver, _stop) = NativeMcpAdapterSession::from_connection(
        connection,
        mcp_binding(),
        MCP_OPERATIONS,
        r.service.clone(),
    )
    .unwrap();
    let (ready, acknowledged) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || driver.run_with_ready(|| ready.send(()).unwrap()));
    write_hello(&mut peer);
    assert_eq!(read_frame(&mut peer)["body"]["selection"]["version"], "0.2");
    write_capabilities(&mut peer);
    assert!(matches!(
        acknowledged.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Empty)
    ));
    write_frame(
        &mut peer,
        "grants",
        json!({"epoch":1,"entries":[{"coglet":C,"operations":["mcp.accounts"],"resources":[],"expires":2_000_000}],"correlation_id":"3".repeat(32)}),
    );
    acknowledged.recv_timeout(TEST_TIMEOUT).unwrap();
    let read = read_frame(&mut peer);
    assert_eq!(read["type"], "read");
    assert_eq!(read["body"]["capability"], "mcp.accounts");
    assert_eq!(read["body"]["correlation_id"], READ);
    assert_eq!(r.state()["supervisor_reads"][READ]["attempted"], true);
    write_frame(
        &mut peer,
        "read_reply",
        json!({"correlation_id":READ,"ok":true,"snapshot":1000,"value":{"servers":[]}}),
    );
    peer.shutdown(std::net::Shutdown::Write).unwrap();
    worker.join().unwrap().unwrap();
    assert_eq!(
        r.state()["supervisor_reads"][READ]["response"]["value"],
        json!({"servers":[]})
    );
    assert_eq!(r.gate.state(), crate::LeaseState::Closed);
}

#[test]
fn app_native_outbound_rejects_peer_grant_of_unselected_operation() {
    let r = RuntimeFixture::with_mcp(true);
    let f = Fixture::new();
    let (approval, _) = approve(TEST_TIMEOUT);
    let connection = connect_fixture(&f, approval).unwrap();
    let mut peer = token_peer(&f);
    let (driver, _stop) = NativeMcpAdapterSession::from_connection(
        connection,
        mcp_binding(),
        MCP_OPERATIONS,
        r.service.clone(),
    )
    .unwrap();
    let worker = std::thread::spawn(move || driver.run());
    write_hello(&mut peer);
    assert_eq!(read_frame(&mut peer)["type"], "hello_reply");
    write_capabilities(&mut peer);
    write_frame(
        &mut peer,
        "grants",
        json!({"epoch":1,"entries":[{"coglet":C,"operations":["mcp.accounts","mcp.catalog"],"resources":[],"expires":2_000_000}],"correlation_id":"3".repeat(32)}),
    );
    assert_eq!(worker.join().unwrap(), Err("fatal surface message".into()));
    assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    assert_eq!(r.state()["supervisor_reads"][READ]["attempted"], false);
}

#[test]
fn app_native_running_session_expiry_refuses_health_after_service_wait() {
    let r = RuntimeFixture::with_mcp(true);
    let f = Fixture::new();
    let (approval, _) = approve(Duration::from_secs(2));
    let cutoff = approval.authority().cutoff();
    let connection = connect_fixture(&f, approval).unwrap();
    let mut peer = token_peer(&f);
    let (driver, _stop) = NativeMcpAdapterSession::from_connection(
        connection,
        mcp_binding(),
        MCP_OPERATIONS,
        r.service.clone(),
    )
    .unwrap();
    let worker = std::thread::spawn(move || driver.run());
    write_hello(&mut peer);
    assert_eq!(read_frame(&mut peer)["type"], "hello_reply");
    let (clock_tx, clock_rx) = std::sync::mpsc::channel();
    {
        let mut service = r.service.lock().unwrap();
        service.test_set_clock_sample(std::sync::Arc::new(move || {
            let _ = clock_tx.send(());
            wait_until(cutoff);
            Ok(("outbound-test-boot".into(), 100))
        }));
        write_frame(
            &mut peer,
            "health",
            json!({"state":"ready","pending":0,"clock":1000,"correlation_id":"6".repeat(32)}),
        );
    }
    clock_rx.recv_timeout(TEST_TIMEOUT).unwrap();
    assert!(worker.join().unwrap().is_err());
    match peer.read(&mut [0]) {
        Ok(0) => (),
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => (),
        other => panic!("expected close with no health frame bytes, got {other:?}"),
    }
}

#[test]
fn app_native_outbound_revoke_cancel_and_join_prevents_later_frames() {
    let r = RuntimeFixture::with_mcp(true);
    let f = Fixture::new();
    let (approval, revoker) = approve(TEST_TIMEOUT);
    let connection = connect_fixture(&f, approval).unwrap();
    let mut peer = token_peer(&f);
    let (driver, stop) = NativeMcpAdapterSession::from_connection(
        connection,
        mcp_binding(),
        MCP_OPERATIONS,
        r.service.clone(),
    )
    .unwrap();
    let worker = std::thread::spawn(move || driver.run());
    write_hello(&mut peer);
    assert_eq!(read_frame(&mut peer)["type"], "hello_reply");
    revoker.revoke();
    drop(stop);
    let result = worker.join().unwrap();
    assert!(
        result == Ok(()) || result == Err("native MCP approval revoked".into()),
        "{result:?}"
    );
    assert_eq!(peer.read(&mut [0]).unwrap(), 0);
}

#[test]
fn app_native_outbound_refuses_managed_coordinator() {
    let r = RuntimeFixture::with_mcp(true);
    let (mut setup, catalog) = {
        let service = r.service.lock().unwrap();
        (service.managed_setup().clone(), (*service.catalog).clone())
    };
    setup["contract_profile"] = json!("surface-0.2");
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .remove("/data/count");
    let directory = tempfile::tempdir().unwrap();
    let mut service = crate::RuntimeService::open_with_catalog(
        &directory.path().join("managed.wal"),
        &setup,
        8,
        catalog,
    )
    .unwrap();
    service
        .managed_install(&json!({"live_commit":"a".repeat(40)}), &"f".repeat(32))
        .unwrap();
    let service = std::sync::Arc::new(std::sync::Mutex::new(service));
    let f = Fixture::new();
    let (approval, _) = approve(TEST_TIMEOUT);
    let connection = connect_fixture(&f, approval).unwrap();
    let mut peer = token_peer(&f);
    let result = NativeMcpAdapterSession::from_connection(
        connection,
        mcp_binding(),
        MCP_OPERATIONS,
        service,
    );
    assert!(matches!(result, Err(e) if e == "native MCP requires an app-owned surface service"));
    assert_eq!(r.gate.state(), crate::LeaseState::Closed);
    assert_eq!(peer.read(&mut [0]).unwrap(), 0);
}

const ACTION: &str = "55555555555555555555555555555555";
const ALL_TEST_OPS: &[&str] = &["mcp.accounts", "mcp.call", "mcp.catalog_changed"];

fn boundary_fixture() -> RuntimeFixture {
    RuntimeFixture::with_mcp_setup(|setup| {
        setup["manifest"]["subscriptions"] = json!(["mcp.catalog_changed"]);
        setup["initial_actions"] = json!([{"id":ACTION,"coglet":C,"capability":"mcp.call",
            "args":{"server":"github","tool":"search","args_json":"{}"},
            "deadline":2_000_000,"correlation_id":ACTION}]);
        setup["initial_effect_ids"]["actions"] = json!([ACTION]);
    })
}

fn attach(
    fixture: &Fixture,
    runtime: &RuntimeFixture,
    lifetime: Duration,
) -> (
    Result<(NativeMcpAdapterSession, crate::socket::AdapterSessionStop)>,
    UnixStream,
    NativeMcpRevoker,
    Instant,
) {
    let (approval, revoker) =
        NativeMcpApproval::from_trusted_supervisor(mcp_binding(), ALL_TEST_OPS, lifetime).unwrap();
    let cutoff = approval.authority().cutoff();
    let connection = connect_fixture(fixture, approval).unwrap();
    let peer = token_peer(fixture);
    let driver = NativeMcpAdapterSession::from_connection(
        connection,
        mcp_binding(),
        ALL_TEST_OPS,
        runtime.service.clone(),
    );
    (driver, peer, revoker, cutoff)
}

fn grants_body(epoch: u64, operations: &[&str], expires: u64) -> Value {
    json!({"epoch":epoch,"entries":[{"coglet":C,"operations":operations,
        "resources":[],"expires":expires}],"correlation_id":"3".repeat(32)})
}

fn send_local(session: &mut crate::SurfaceSession, kind: &str, body: Value) -> i32 {
    session.send(&crate::cbor(&json!({"type":kind,"body":body})).unwrap(), 0)
}

fn prepared_driver(
    r: &RuntimeFixture,
    expires: u64,
    lifetime: Duration,
) -> (
    NativeMcpAdapterSession,
    crate::socket::AdapterSessionStop,
    UnixStream,
    NativeMcpRevoker,
    Instant,
) {
    let f = Fixture::new();
    let (driver, mut peer, revoker, cutoff) = attach(&f, r, lifetime);
    let (mut driver, stop) = driver.unwrap();
    // Use the same encoded hello and catalog as the AF_UNIX driver tests.
    let (mut writer, mut reader) = UnixStream::pair().unwrap();
    write_hello(&mut writer);
    write_capabilities(&mut writer);
    for _ in 0..2 {
        let mut size = [0; 4];
        reader.read_exact(&mut size).unwrap();
        let mut raw = vec![0; u32::from_be_bytes(size) as usize];
        reader.read_exact(&mut raw).unwrap();
        assert_eq!(driver.test_session().send(&raw, 0), 0);
    }
    driver.test_flush().unwrap();
    assert_eq!(read_frame(&mut peer)["type"], "hello_reply");
    assert_eq!(
        send_local(
            driver.test_session(),
            "grants",
            grants_body(1, ALL_TEST_OPS, expires)
        ),
        0
    );
    (driver, stop, peer, revoker, cutoff)
}

fn assert_no_native_bytes(peer: &mut UnixStream) {
    peer.set_nonblocking(true).unwrap();
    let got = peer.read(&mut [0]);
    assert!(
        matches!(got, Ok(0))
            || matches!(got, Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "{got:?}"
    );
}

#[test]
fn app_native_queued_effects_recheck_original_grant_and_preserve_retry_bytes() {
    for cut in ["read expiry", "action expiry", "epoch", "permit"] {
        let r = boundary_fixture();
        let (mut driver, _stop, mut peer, _, _) = prepared_driver(&r, 251_000, TEST_TIMEOUT);
        driver.test_session().pump_dispatch(0).unwrap();
        let state = r.state();
        assert_eq!(state["supervisor_reads"][READ]["attempted"], true);
        let bytes = hex::decode(
            state["dispatches"][ACTION]["envelope_hex"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(driver.test_session().output_depth(), 2);
        if cut != "read expiry" {
            // Isolate the queued action. The one-shot supervisor read stays
            // attempted, so reconnect will only reconcile the action.
            let read: Value = coglet_types::decode_profile(&driver.test_session().pop().unwrap())
                .unwrap()
                .deserialized()
                .unwrap();
            assert_eq!(read["type"], "read");
        }
        if cut == "epoch" {
            assert_eq!(
                send_local(
                    driver.test_session(),
                    "grants",
                    grants_body(2, &["mcp.accounts"], 2_000_000)
                ),
                0
            );
        } else if cut != "permit" {
            let (entered, at_barrier) = std::sync::mpsc::channel();
            let (resume, released) = std::sync::mpsc::channel();
            let released = std::sync::Mutex::new(released);
            r.service
                .lock()
                .unwrap()
                .test_set_clock_sample(std::sync::Arc::new(move || {
                    entered.send(()).unwrap();
                    released.lock().unwrap().recv_timeout(TEST_TIMEOUT).unwrap();
                    Ok(("outbound-test-boot".into(), 250_100))
                }));
            let worker = std::thread::spawn(move || driver.test_flush());
            at_barrier.recv_timeout(TEST_TIMEOUT).unwrap();
            assert_no_native_bytes(&mut peer);
            resume.send(()).unwrap();
            assert!(worker.join().unwrap().is_err(), "{cut}");
            assert_no_native_bytes(&mut peer);
            continue;
        }
        if cut == "epoch" {
            assert!(driver.test_flush().is_err());
            assert_no_native_bytes(&mut peer);
        } else {
            // Same retained bytes can reconcile through a fresh grant, even
            // though the immutable wire envelope still carries epoch 1.
            driver.test_session().disconnect();
            drop(driver);
            let f = Fixture::new();
            let (next, mut peer, _, _) = attach(&f, &r, TEST_TIMEOUT);
            let (next, _stop) = next.unwrap();
            let worker = std::thread::spawn(move || next.run());
            write_hello(&mut peer);
            assert_eq!(read_frame(&mut peer)["type"], "hello_reply");
            write_capabilities(&mut peer);
            write_frame(&mut peer, "grants", grants_body(2, ALL_TEST_OPS, 2_000_000));
            let mut header = [0; 4];
            peer.read_exact(&mut header).unwrap();
            let mut emitted = vec![0; u32::from_be_bytes(header) as usize];
            peer.read_exact(&mut emitted).unwrap();
            assert_eq!(emitted, bytes);
            peer.shutdown(std::net::Shutdown::Write).unwrap();
            worker.join().unwrap().unwrap();
        }
    }
}

#[test]
fn app_native_receipts_recheck_after_waiting_for_service() {
    for (kind, cut) in [
        ("read_reply", "revoke"),
        ("read_reply", "deadline"),
        ("read_reply", "epoch"),
        ("accept", "revoke"),
        ("accept", "app expiry"),
        ("accept", "permit"),
    ] {
        let r = boundary_fixture();
        let lifetime = if cut == "app expiry" {
            Duration::from_millis(700)
        } else {
            TEST_TIMEOUT
        };
        let (mut driver, _stop, mut peer, revoker, cutoff) =
            prepared_driver(&r, 2_000_000, lifetime);
        driver.test_session().pump_dispatch(0).unwrap();
        driver.test_flush().unwrap();
        assert_eq!(read_frame(&mut peer)["type"], "read");
        assert_eq!(read_frame(&mut peer)["type"], "act");
        let (entered, at_barrier) = std::sync::mpsc::channel();
        let (resume, released) = std::sync::mpsc::channel();
        driver.test_session().test_before_native_receipt = Some(Box::new(move || {
            entered.send(()).unwrap();
            released.recv_timeout(TEST_TIMEOUT).unwrap();
        }));
        let worker = std::thread::spawn(move || {
            let body = if kind == "read_reply" {
                json!({"correlation_id":READ,"ok":true,"snapshot":1000,"value":{"servers":[]}})
            } else {
                json!({"id":ACTION,"correlation_id":ACTION,"accepted":false,
                    "error":{"code":"permission_denied","message":"refused","retryable":false}})
            };
            send_local(driver.test_session(), kind, body)
        });
        at_barrier.recv_timeout(TEST_TIMEOUT).unwrap();
        let mut locked = r.service.lock().unwrap();
        resume.send(()).unwrap();
        match cut {
            "revoke" => revoker.revoke(),
            "app expiry" => wait_until(cutoff),
            "deadline" => locked.test_set_clock_sample(std::sync::Arc::new(|| {
                Ok(("outbound-test-boot".into(), 1_000_100))
            })),
            "epoch" => locked.record_surface_epoch(S, 2).unwrap(),
            "permit" => (),
            _ => unreachable!(),
        }
        drop(locked);
        assert_eq!(
            worker.join().unwrap(),
            if cut == "permit" { 0 } else { -2 },
            "{kind} {cut}"
        );
        let state = r.state();
        assert_eq!(
            state["dispatches"][ACTION]["accept"].is_object(),
            cut == "permit"
        );
        assert_eq!(
            state["dispatches"][ACTION]["terminal_at"].is_u64(),
            cut == "permit"
        );
        assert_eq!(state["staged_boundary"].is_object(), cut == "permit");
        assert!(state["supervisor_reads"][READ]["response"].is_null());
    }
}

#[test]
fn app_native_exclusive_attachment_preserves_incumbent_generation() {
    let r = boundary_fixture();
    let (mut incumbent, _stop, _peer, _, _) = prepared_driver(&r, 2_000_000, TEST_TIMEOUT);
    assert_eq!(
        send_local(
            incumbent.test_session(),
            "event",
            json!({
                "kind":"mcp.catalog_changed","source":S,"seq":1,"logical_time":1000,
                "correlation_id":"6".repeat(32),"payload":{"server":"github","revision":2,
                "added_reads":1,"added_writes":0}
            })
        ),
        0
    );
    let before = r.state();
    assert_eq!(before["private_events"].as_object().unwrap().len(), 1);
    let (ready, reached) = std::sync::mpsc::channel();
    let (continue_tx, continue_rx) = std::sync::mpsc::channel();
    let f = Fixture::new();
    let worker = std::thread::scope(|scope| {
        let runtime = &r;
        let thread = scope.spawn(move || {
            ready.send(()).unwrap();
            continue_rx.recv_timeout(TEST_TIMEOUT).unwrap();
            let (sibling, mut peer, _, _) = attach(&f, runtime, TEST_TIMEOUT);
            assert!(matches!(sibling, Err(e) if e.contains("exclusive attachment")));
            assert_no_native_bytes(&mut peer);
        });
        reached.recv_timeout(TEST_TIMEOUT).unwrap();
        continue_tx.send(()).unwrap();
        thread.join()
    });
    worker.unwrap();
    assert!(crate::SurfaceSession::with_service(mcp_binding(), r.service.clone()).is_err());
    assert_eq!(r.state()["private_events"], before["private_events"]);
    incumbent.test_session().disconnect();
    assert!(r.state()["private_events"].as_object().unwrap().is_empty());
    let f = Fixture::new();
    let (next, _peer, _, _) = attach(&f, &r, TEST_TIMEOUT);
    let (mut next, _stop) = next.unwrap();
    assert_eq!(next.test_session().grant_epoch(), 1);
    // This driver inherits the durable high-water mark but owns no generation.
    next.test_session().disconnect();
    assert_eq!(r.state()["surface_epochs"][S], 1);
}

#[cfg(feature = "native-engine")]
#[test]
fn app_native_cached_approval_fences_real_guest_entry() {
    for cut in [
        "cached revoke",
        "prepared revoke",
        "fence revoke",
        "prepared expiry",
        "permit",
    ] {
        let wasm = wat::parse_str(
            "(module (memory (export \"memory\") 1 2)
                (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0)
                (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))",
        )
        .unwrap();
        let r = RuntimeFixture::with_mcp_setup(|setup| {
            setup["manifest"]["subscriptions"] = json!([]);
            setup["manifest"]["required_capabilities"] =
                json!(["mcp.accounts", "expression.set_expression"]);
            setup["manifest"]["exclusive_outputs"] = json!(["display.face"]);
            setup["manifest"]["budgets"]["compute_mode"] = json!(coglet_engine_wamr::COMPUTE_MODE);
            setup["manifest"]["budgets"]["compute"] = json!(100_000);
            setup["manifest"]["budgets"]["memory_pages"] = json!(2);
            setup["manifest"]["budgets"]["wall_time_us"] = json!(5_000_000);
            setup["manifest"]["budgets"]["host_bytes"] = json!(1_000_000);
            setup["initial_timers"] = json!([{"id":"d".repeat(32),"at":0}]);
            setup["initial_effect_ids"]["timers"] = json!(["d".repeat(32)]);
            setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&wasm));
            let raw = hex::decode(
                setup["initial_files"]["/code/build/provenance.cbor"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
            let mut provenance = crate::profile_codec::decode_build_record(&raw).unwrap();
            provenance["rewritten_sha256"] = json!(crate::digest(&wasm));
            setup["initial_files"]["/code/build/provenance.cbor"] =
                json!(hex::encode(crate::cbor(&provenance).unwrap()));
        });
        let lifetime = if cut == "prepared expiry" {
            Duration::from_millis(800)
        } else {
            TEST_TIMEOUT
        };
        let (mut mcp, _stop, _peer, revoker, cutoff) = prepared_driver(&r, 2_000_000, lifetime);
        {
            let mut service = r.service.lock().unwrap();
            service
                .enable_native(crate::NativeSchedule {
                    trace_id: "5".repeat(32),
                    seed: 7,
                    runtime_bytes: 8_388_608,
                    stack_bytes: 65_536,
                })
                .unwrap();
            service.queue_due_timers(0).unwrap();
            service
                .refresh_execution_source(mcp.test_session(), 0)
                .unwrap();
        }

        let face_surface = format!("surface:{}", "c".repeat(64));
        let mut face = crate::SurfaceSession::with_service(
            SurfaceBinding::new(face_surface.clone(), vec![C.into()]).unwrap(),
            r.service.clone(),
        )
        .unwrap();
        assert_eq!(
            send_local(
                &mut face,
                "hello",
                json!({"surface":face_surface,
            "offer":{"versions":["0.2"]},"clock":1000,"correlation_id":"1".repeat(32)})
            ),
            0
        );
        assert_eq!(
            send_local(
                &mut face,
                "capabilities",
                json!({"revision":1,"clock":1000,
            "entries":[{"name":"expression.control","events":[],"reads":[],"actions":["expression.set_expression"],
                "exclusive":["display.face"],"schemas":{"expression.set_expression":"https://coglet.dev/spec/messages/expression.schema.json#/$defs/set-expression"}}],
            "correlation_id":"2".repeat(32)})
            ),
            0
        );
        assert_eq!(
            send_local(
                &mut face,
                "grants",
                json!({"epoch":1,"entries":[{
            "coglet":C,"operations":["expression.set_expression"],"resources":["display.face"],"expires":2_000_000}],
            "correlation_id":"3".repeat(32)})
            ),
            0
        );
        let (entered, at_barrier) = std::sync::mpsc::channel();
        let (resume, released) = std::sync::mpsc::channel();
        let barrier = move || {
            entered.send(()).unwrap();
            released.recv_timeout(TEST_TIMEOUT).unwrap();
        };
        if cut == "cached revoke" {
            revoker.revoke();
        } else if cut == "fence revoke" {
            r.service.lock().unwrap().test_before_next_commit(barrier);
        } else {
            r.service.lock().unwrap().test_native_prepared = Some(Box::new(barrier));
        }
        let service = r.service.clone();
        let worker =
            std::thread::spawn(move || crate::RuntimeService::run_native(&service, &face, 0));
        if cut != "cached revoke" {
            at_barrier.recv_timeout(TEST_TIMEOUT).unwrap();
            match cut {
                "prepared expiry" => wait_until(cutoff),
                "permit" => (),
                _ => revoker.revoke(),
            }
            resume.send(()).unwrap();
        }
        worker.join().unwrap().unwrap();
        // Keep the MCP driver alive and idle throughout. There is no disconnect
        // or source refresh to hide a stale execution-lease admission.
        let records = r.service.lock().unwrap().records().to_vec();
        assert_eq!(records.len(), usize::from(cut == "permit"), "{cut}");
        if cut == "permit" {
            assert_eq!(records[0]["status"], "committed");
        }
        assert!(
            r.state()["runtime"]["unresolved_attempt"].is_null(),
            "{cut}"
        );
    }
}
