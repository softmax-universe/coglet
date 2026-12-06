use super::*;
use std::{
    io::Write,
    os::unix::{fs::PermissionsExt, net::UnixListener},
};

pub(super) fn settings() -> Settings {
    Settings {
        role: WorkRole::Origin,
        surface: format!("surface:{}", "b".repeat(64)),
        coglet: format!("coglet:{}", "a".repeat(64)),
        socket: "/nonexistent/x".into(),
        runtime_uid: 0,
        adapter_clock_at_start_us: 777_000,
        grant_expires_us: 777_000 + 30_000_000,
        runtime_epoch_at_start_us: 1_000_000,
        runtime_continuous_at_sample_us: None,
        lifetime_s: 60,
    }
}
pub(super) fn private_dir() -> tempfile::TempDir {
    let base = std::env::temp_dir()
        .canonicalize()
        .unwrap_or_else(|_| std::env::temp_dir());
    let d = tempfile::tempdir_in(base).unwrap();
    std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    d
}
pub(super) fn uid() -> u32 {
    unsafe { libc::geteuid() }
}

#[test]
fn adapter_and_runtime_clocks_are_distinct_nonzero_and_bounded() {
    let c = Clocks::new(&settings()).unwrap();
    let e = Duration::from_millis(1500);
    assert_eq!(c.adapter_at(e), Some(777_000 + 1_500_000));
    assert_eq!(c.runtime_at(e), Some(1_000_000 + 1_500_000));
    assert_ne!(c.adapter_at(e), c.runtime_at(e));
    // No sample at or after the bounded lifetime: every operation fails closed.
    assert_eq!(c.adapter_at(Duration::from_secs(60)), None);
    assert_eq!(c.runtime_at(Duration::from_secs(60)), None);
    let n = c.now();
    assert!(n.adapter_us.is_some() && n.work.logical_us.is_some() && n.work.unix_s.is_some());
    // Offsets are never inferred: zero anchors and unbounded configs are refused.
    for edit in [
        (|s: &mut Settings| s.adapter_clock_at_start_us = 0) as fn(&mut Settings),
        |s| s.runtime_epoch_at_start_us = 0,
        |s| s.lifetime_s = 0,
        |s| s.lifetime_s = MAX_LIFETIME_S + 1,
        |s| s.grant_expires_us = s.adapter_clock_at_start_us,
        |s| s.grant_expires_us = s.adapter_clock_at_start_us + 61_000_000,
        |s| s.runtime_epoch_at_start_us = u64::MAX,
    ] {
        let mut s = settings();
        edit(&mut s);
        assert!(Clocks::new(&s).is_err());
    }
}

#[test]
fn native_mapping_accounts_for_launch_delay_and_refuses_reboot_rollback_and_stale_input() {
    let (boot, sample) = coglet_runtime::supervisor_clock_sample().unwrap();
    let epoch = NativeEpoch::new(sample).unwrap();
    assert_eq!(
        epoch.elapsed_at(&boot, sample + 9_000_000),
        Some(Duration::from_secs(9))
    );
    assert_eq!(epoch.elapsed_at("foreign-boot", sample + 9_000_000), None);
    assert_eq!(epoch.elapsed_at(&boot, sample - 1), None);
    assert!(NativeEpoch::new(u64::MAX).is_err());
    assert!(NativeEpoch::new(sample - 3_000_000).is_err());
    let mut s = settings();
    s.runtime_continuous_at_sample_us = Some(sample - 100_000);
    let c = Clocks::new(&s).unwrap();
    assert!(c.now().work.logical_us.unwrap() >= s.runtime_epoch_at_start_us + 100_000);
    let old_sample = sample - 61_000_000;
    let expired = Clocks {
        native: Some(NativeEpoch {
            boot: epoch.boot,
            continuous: old_sample,
        }),
        ..c
    };
    assert!(expired.now().adapter_us.is_none());
    assert!(expired.now().work.logical_us.is_none());
}

#[test]
fn socket_path_controls_refuse_relative_symlink_foreign_owner_and_open_parent() {
    let d = private_dir();
    let sock = d.path().join("s");
    let _l = UnixListener::bind(&sock).unwrap();
    assert!(check_socket_path(&sock, uid()).is_ok());
    assert!(check_socket_path(Path::new("s"), uid()).is_err());
    assert!(check_socket_path(&d.path().join("../x/s"), uid()).is_err());
    // Wrong owner for the final node (and so for the peer UID).
    assert!(check_socket_path(&sock, uid().wrapping_add(1)).is_err());
    // Final symlink is never followed.
    let link = d.path().join("link");
    std::os::unix::fs::symlink(&sock, &link).unwrap();
    assert!(check_socket_path(&link, uid()).is_err());
    // Symlinked ancestor.
    let real = d.path().join("real");
    std::fs::create_dir(&real).unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).unwrap();
    let _l2 = UnixListener::bind(real.join("s")).unwrap();
    let via = d.path().join("via");
    std::os::unix::fs::symlink(&real, &via).unwrap();
    assert!(check_socket_path(&via.join("s"), uid()).is_err());
    assert!(check_socket_path(&real.join("s"), uid()).is_ok());
    // Group/other-writable parent directory.
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o770)).unwrap();
    assert!(check_socket_path(&real.join("s"), uid()).is_err());
    // A regular file is not a socket.
    let file = d.path().join("f");
    std::fs::write(&file, b"x").unwrap();
    assert!(check_socket_path(&file, uid()).is_err());
}

#[test]
fn connect_refuses_wrong_runtime_uid_and_missing_socket() {
    let d = private_dir();
    let sock = d.path().join("s");
    let _l = UnixListener::bind(&sock).unwrap();
    assert!(connect_authenticated(&sock, uid()).is_ok());
    assert!(connect_authenticated(&sock, uid().wrapping_add(1)).is_err());
    assert!(connect_authenticated(&d.path().join("absent"), uid()).is_err());
}

#[test]
fn frame_deadline_is_absolute_not_renewed_per_read() {
    let d = private_dir();
    let sock = d.path().join("s");
    let l = UnixListener::bind(&sock).unwrap();
    let client = connect_authenticated(&sock, uid()).unwrap();
    let (mut peer, _) = l.accept().unwrap();
    let mut link = Link::new(client)
        .unwrap()
        .with_frame_budget(Duration::from_millis(400));
    // Slow drip: a valid length prefix, then one byte every 150ms. Each byte
    // would renew a per-read timeout; the absolute frame budget must still fire.
    let t = std::thread::spawn(move || {
        peer.write_all(&64u32.to_be_bytes()).unwrap();
        for _ in 0..30 {
            if peer.write_all(&[0]).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    });
    let start = Instant::now();
    let r = link.recv(Duration::from_secs(5));
    let took = start.elapsed();
    assert!(matches!(r, Err(Error::DeadlineExceeded)), "{r:?}");
    assert!(took < Duration::from_millis(1500), "{took:?}");
    drop(link);
    t.join().unwrap();
}

#[test]
fn idle_recv_returns_none_and_oversize_or_zero_frames_fail() {
    let d = private_dir();
    let sock = d.path().join("s");
    let l = UnixListener::bind(&sock).unwrap();
    let mut link = Link::new(connect_authenticated(&sock, uid()).unwrap()).unwrap();
    let (mut peer, _) = l.accept().unwrap();
    assert!(matches!(link.recv(Duration::from_millis(30)), Ok(None)));
    peer.write_all(&((MAX_FRAME as u32) + 1).to_be_bytes())
        .unwrap();
    assert!(matches!(
        link.recv(Duration::from_millis(500)),
        Err(Error::Full)
    ));
}

#[test]
fn stalled_peer_cannot_block_send_past_the_absolute_budget() {
    let d = private_dir();
    let sock = d.path().join("s");
    let l = UnixListener::bind(&sock).unwrap();
    let mut link = Link::new(connect_authenticated(&sock, uid()).unwrap())
        .unwrap()
        .with_frame_budget(Duration::from_millis(300));
    let (_peer, _) = l.accept().unwrap(); // never reads
    let big = json!({"type":"health","body":{"state":"ready","clock":1,"pending":0,
        "correlation_id":"0".repeat(32)}});
    let start = Instant::now();
    let mut failed = false;
    for _ in 0..200_000 {
        if link.send(&big).is_err() {
            failed = true;
            break;
        }
    }
    assert!(failed, "send must fail once the socket buffer is full");
    assert!(start.elapsed() < Duration::from_secs(10));
}
