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
    let worker = std::thread::spawn(move || driver.run());
    write_hello(&mut peer);
    assert_eq!(read_frame(&mut peer)["body"]["selection"]["version"], "0.2");
    write_capabilities(&mut peer);
    write_frame(
        &mut peer,
        "grants",
        json!({"epoch":1,"entries":[{"coglet":C,"operations":["mcp.accounts"],"resources":[],"expires":2_000_000}],"correlation_id":"3".repeat(32)}),
    );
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
