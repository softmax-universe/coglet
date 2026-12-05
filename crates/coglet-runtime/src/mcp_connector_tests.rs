use super::*;
use std::{
    io::Read,
    os::unix::{fs::PermissionsExt, net::UnixListener},
};

struct Fixture {
    directory: tempfile::TempDir,
    listener: UnixListener,
    policy: MCPPeerPolicy,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = directory.path().join("mcp.sock");
        let listener = UnixListener::bind(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        Self {
            directory,
            listener,
            policy: MCPPeerPolicy {
                uid: unsafe { libc::geteuid() },
                team_id: "ABCDEFGHI1".into(),
            },
        }
    }
    fn path(&self) -> std::path::PathBuf {
        self.directory.path().join("mcp.sock")
    }
    fn assert_no_bytes(&self) {
        let (mut peer, _) = self.listener.accept().unwrap();
        let mut bytes = Vec::new();
        peer.read_to_end(&mut bytes).unwrap();
        assert!(bytes.is_empty());
    }
}
#[test]
fn native_rejection_precedes_bearer() {
    let f = Fixture::new();
    let gate = OutputGate::new_closed();
    gate.enable().unwrap();
    let result = connect_validated(
        &f.path(),
        &[0xAB; 32],
        &f.policy,
        &gate,
        Duration::from_secs(1),
        |stream, _| {
            let (mut peer, _) = f.listener.accept().unwrap();
            peer.set_nonblocking(true).unwrap();
            let mut byte = [0];
            assert_eq!(
                peer.read(&mut byte).unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            // Socket has exposed no bearer at the validation boundary.
            assert!(stream.peer_addr().is_ok());
            Err("test signature rejected".into())
        },
    );
    assert!(result.is_err());
}
#[test]
fn successful_validation_then_exact_token_and_blocking_stream() {
    let f = Fixture::new();
    let gate = OutputGate::new_closed();
    gate.enable().unwrap();
    let stream = connect_validated(
        &f.path(),
        &[0xAB; 32],
        &f.policy,
        &gate,
        Duration::from_secs(1),
        |_, _| Ok(()),
    )
    .unwrap();
    use std::os::fd::AsRawFd;
    assert_eq!(
        unsafe { libc::fcntl(stream.as_raw_fd(), libc::F_GETFL) } & libc::O_NONBLOCK,
        0
    );
    drop(stream);
    let (mut peer, _) = f.listener.accept().unwrap();
    let mut bytes = Vec::new();
    peer.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, [0xAB; 32]);
}
#[test]
fn closed_and_revoked_gate_never_publish() {
    for revoked in [false, true] {
        let f = Fixture::new();
        let gate = OutputGate::new_closed();
        if revoked {
            gate.enable().unwrap();
            gate.revoke().unwrap();
        }
        assert!(
            connect_validated(
                &f.path(),
                &[7; 32],
                &f.policy,
                &gate,
                Duration::from_secs(1),
                |_, _| Ok(())
            )
            .is_err()
        );
        assert!(!gate.is_open());
        f.assert_no_bytes();
    }
}
#[test]
fn revoke_during_validation_never_publishes() {
    let f = Fixture::new();
    let gate = OutputGate::new_closed();
    gate.enable().unwrap();
    assert!(
        connect_validated(
            &f.path(),
            &[7; 32],
            &f.policy,
            &gate,
            Duration::from_secs(1),
            |_, _| gate.revoke()
        )
        .is_err()
    );
    f.assert_no_bytes();
}
#[test]
fn validation_overrun_never_publishes() {
    let f = Fixture::new();
    let gate = OutputGate::new_closed();
    gate.enable().unwrap();
    assert!(
        connect_validated(
            &f.path(),
            &[7; 32],
            &f.policy,
            &gate,
            Duration::from_millis(50),
            |_, _| {
                std::thread::sleep(Duration::from_millis(75));
                Ok(())
            }
        )
        .is_err()
    );
    f.assert_no_bytes();
}
#[test]
fn invalid_policy_timeout_and_path_fail_before_validator() {
    let f = Fixture::new();
    let gate = OutputGate::new_closed();
    for team in ["", "ABC", "abcdefghij", "ABCDEFGHI_", "ABCDEFGHI\""] {
        let policy = MCPPeerPolicy {
            uid: f.policy.uid,
            team_id: team.into(),
        };
        assert!(
            connect_validated(
                &f.path(),
                &[1; 32],
                &policy,
                &gate,
                Duration::from_secs(1),
                |_, _| panic!("validator called")
            )
            .is_err()
        );
    }
    assert!(
        connect_validated(
            &f.path(),
            &[1; 32],
            &f.policy,
            &gate,
            Duration::ZERO,
            |_, _| panic!("validator called")
        )
        .is_err()
    );
    for (path, mode) in [(f.path(), 0o666), (f.directory.path().to_path_buf(), 0o755)] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        assert!(
            connect_validated(
                &f.path(),
                &[1; 32],
                &f.policy,
                &gate,
                Duration::from_secs(1),
                |_, _| panic!("validator called")
            )
            .is_err()
        );
    }
}
#[test]
fn symlinks_and_wrong_owner_are_refused() {
    let f = Fixture::new();
    let link = f.directory.path().join("link.sock");
    std::os::unix::fs::symlink(f.path(), &link).unwrap();
    assert!(check_path(&link, f.policy.uid).is_err());
    let parent_link = f.directory.path().join("parent");
    std::os::unix::fs::symlink(f.directory.path(), &parent_link).unwrap();
    assert!(check_path(&parent_link.join("mcp.sock"), f.policy.uid).is_err());
    assert!(check_path(&f.path(), f.policy.uid.wrapping_add(1)).is_err());
}
#[cfg(target_os = "macos")]
#[test]
fn native_validator_rejects_actual_test_binary_before_bearer() {
    // Cargo's multithreaded test runner cannot install process custody. Exercise
    // native authentication through the private transport seam; the separate
    // executable harness proves the public API with real bootstrap custody.
    // The peer is this cargo test process, not SoftmaxMCPHost.
    let f = Fixture::new();
    let gate = OutputGate::new_closed();
    gate.enable().unwrap();
    assert!(
        connect_validated(
            &f.path(),
            &[9; 32],
            &f.policy,
            &gate,
            Duration::from_secs(5),
            native_validate,
        )
        .is_err()
    );
    f.assert_no_bytes();
}

#[test]
fn public_connector_rejects_foreign_custody_before_connecting() {
    let f = Fixture::new();
    let gate = OutputGate::new_closed();
    gate.enable().unwrap();
    // Only the private unit test can construct this invalid witness. The public
    // installer cannot return one without successfully installing native policy.
    let custody = MCPProcessCustody { pid: 0 };
    let error = connect_mcp(
        &custody,
        &f.path(),
        &[9; 32],
        &f.policy,
        &gate,
        Duration::from_secs(1),
    )
    .unwrap_err();
    assert_eq!(error, "MCP process custody belongs to another process");
    f.listener.set_nonblocking(true).unwrap();
    assert!(matches!(f.listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
}

#[cfg(not(target_os = "macos"))]
#[test]
fn public_custody_installer_fails_closed_off_macos() {
    for _ in 0..2 {
        assert_eq!(
            install_process_custody().unwrap_err(),
            "MCP process custody requires macOS"
        );
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
#[path = "native_mcp_transport_tests.rs"]
mod app_native;
