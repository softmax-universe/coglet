//! Synthetic regression controls derived from independent review R1-R4.
#![cfg(all(target_os = "linux", feature = "device", feature = "native-engine"))]
use coglet_runtime::{DeviceConfig, DeviceHandler, GatewayReadiness, ReadinessProfile, TargetPin};
use serde_json::json;
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
    },
    sync::Arc,
    time::Duration,
};
#[allow(dead_code)]
#[path = "../../../coglet-proto/tests/support/channel_binding.rs"]
mod binding_support;
const C: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
fn reply() -> String {
    json!({"version":2,"ok":true,"challenge":C,"daemon_instance":"d".repeat(64),
        "session_epoch":"e".repeat(64),"session_binding":"f".repeat(64),"target":"t","lifecycle":"running",
        "gateway_origin":{"trace_id":"11".repeat(16),"coglet":"t","code_hash":"a".repeat(64),
        "manifest_hash":"b".repeat(64),"code_tree_hash":"c".repeat(40)}})
    .to_string()
}
fn query_with(text: String, fragmented: bool) -> Result<GatewayReadiness, String> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let pair = rt.block_on(binding_support::Pair::new(0x41, true));
    let text = text.replace(
        &"f".repeat(64),
        &hex::encode(pair.hub.channel_binding().unwrap()),
    );
    let dir = tempfile::Builder::new().prefix("rr-").tempdir().unwrap();
    let socket = dir.path().join("s");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = Vec::new();
        loop {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            request.push(byte[0]);
            if byte[0] == b'\n' {
                break;
            }
            assert!(request.len() <= 1024);
        }
        if fragmented {
            for chunk in text.as_bytes().chunks(127) {
                if stream.write_all(chunk).is_err() {
                    break;
                }
            }
        } else {
            let _ = stream.write_all(text.as_bytes());
        }
    });
    let result =
        GatewayReadiness::query(&socket, unsafe { libc::geteuid() }, "t", C, None, &pair.hub);
    server.join().unwrap();
    result
}
#[test]
fn readiness_rejects_duplicate_reply_members_at_every_level() {
    assert!(query_with(reply() + "\n", false).is_ok());
    for (from, to) in [
        ("\"ok\":true", "\"ok\":false,\"ok\":true"),
        ("\"coglet\":\"t\"", "\"coglet\":\"u\",\"coglet\":\"t\""),
    ] {
        assert!(query_with(reply().replacen(from, to, 1) + "\n", false).is_err());
    }
}
#[test]
fn readiness_reply_limit_is_checked_before_newline_parsing() {
    for size in [8192, 8193] {
        for fragmented in [false, true] {
            let mut text = reply();
            text.extend(std::iter::repeat_n(' ', size - text.len()));
            text.push('\n');
            assert_eq!(
                query_with(text, fragmented).is_ok(),
                size == 8192,
                "size={size},fragmented={fragmented}"
            );
        }
    }
}
#[test]
fn readiness_query_refuses_saturated_listener_without_waiting() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let pair = rt.block_on(binding_support::Pair::new(0x43, true));
    let dir = tempfile::Builder::new().prefix("rc-").tempdir().unwrap();
    let socket = dir.path().join("s");
    let listener = UnixListener::bind(&socket).unwrap();
    assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 0) }, 0);
    let _filler = UnixStream::connect(&socket).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let path = socket.clone();
    let worker = std::thread::spawn(move || {
        tx.send(GatewayReadiness::query(
            &path,
            unsafe { libc::geteuid() },
            "t",
            C,
            None,
            &pair.hub,
        ))
        .unwrap();
    });
    let result = rx.recv_timeout(Duration::from_secs(1));
    drop(listener);
    worker.join().unwrap();
    assert!(result.expect("connect waited on listener").is_err());
}
fn handler(root: &std::path::Path) -> DeviceHandler {
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let target: TargetPin=serde_json::from_value(json!({"grant_generation":1,"delegation_generation":1,
        "native_schedule":{"trace_id":"11".repeat(16),"seed":1,"runtime_bytes":8_388_608,"stack_bytes":65_536},
        "gateway_origin":{"trace_id":"11".repeat(16),"coglet":"t","code_hash":"a".repeat(64),
        "manifest_hash":"b".repeat(64),"code_tree_hash":"c".repeat(40)}})).unwrap();
    let config = DeviceConfig {
        hub: iroh::SecretKey::from_bytes(&[1; 32]).public(),
        device: iroh::SecretKey::from_bytes(&[2; 32]).public(),
        wal_root: root.join("wal"),
        quarantine: root.join("quarantine"),
        catalog: json!([]),
        grants: json!({}),
        kill_switch: None,
        targets: BTreeMap::from([("t".into(), target)]),
        adapter: None,
        profile: None,
    };
    let authority =
        coglet_proto::authority::Authority::open(root.join("authority.sqlite")).unwrap();
    DeviceHandler::new(
        config,
        authority,
        root.join("no-validator"),
        Arc::new(|| Some(100)),
    )
    .unwrap()
}
fn profile(root: &std::path::Path) -> ReadinessProfile {
    ReadinessProfile {
        socket: root.join("s"),
        uid: unsafe { libc::geteuid() },
        target: "t".into(),
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn readiness_bind_refuses_saturated_live_probe_without_unlinking() {
    let dir = tempfile::Builder::new().prefix("rb-").tempdir().unwrap();
    let h = handler(dir.path());
    let profile = profile(dir.path());
    let socket = profile.socket.clone();
    let listener = UnixListener::bind(&socket).unwrap();
    assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 0) }, 0);
    let _filler = UnixStream::connect(&socket).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        tx.send(h.bind_readiness_endpoint(&profile).map(|_| ()))
            .unwrap();
    });
    let result = rx.recv_timeout(Duration::from_secs(1));
    assert!(socket.exists());
    drop(listener);
    worker.join().unwrap();
    assert!(result.expect("startup waited on live listener").is_err());
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn readiness_owner_serializes_reclaim_and_releases_on_shutdown() {
    let pair = binding_support::Pair::new(0x45, true).await;
    let dir = tempfile::Builder::new().prefix("ro-").tempdir().unwrap();
    let h = handler(dir.path());
    let p = profile(dir.path());
    let endpoint = h.bind_readiness_endpoint(&p).unwrap();
    assert!(
        h.bind_readiness_endpoint(&p)
            .err()
            .unwrap()
            .contains("already owned")
    );
    drop(endpoint);
    assert!(!p.socket.exists());
    let worker = h.bind_readiness_endpoint(&p).unwrap().start().unwrap();
    assert!(h.bind_readiness_endpoint(&p).is_err());
    // Fill a reader without a newline; owned shutdown must wait only its finite deadline.
    let mut idle = UnixStream::connect(&p.socket).unwrap();
    idle.write_all(b"{").unwrap();
    // A subsequent completed sample proves the accept loop passed the earlier
    // idle connection. Shutdown must join its still-bounded reader, not orphan it.
    let err = GatewayReadiness::query(
        &p.socket,
        unsafe { libc::geteuid() },
        "t",
        C,
        None,
        &pair.hub,
    )
    .unwrap_err();
    assert!(err.contains("unavailable"));
    let start = std::time::Instant::now();
    drop(worker);
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(!p.socket.exists());
    let endpoint = h.bind_readiness_endpoint(&p).unwrap();
    drop(endpoint);
    // A no-listener stale socket is reclaimed only while owning the lock.
    let stale = UnixListener::bind(&p.socket).unwrap();
    drop(stale);
    drop(h.bind_readiness_endpoint(&p).unwrap());
    // A hardlinked lock inode cannot be an exclusive ownership boundary.
    std::fs::hard_link(dir.path().join("s.lock"), dir.path().join("alias")).unwrap();
    assert!(h.bind_readiness_endpoint(&p).is_err());
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn readiness_denies_configured_caller_uid_before_disclosure() {
    let pair = binding_support::Pair::new(0x47, true).await;
    let dir = tempfile::Builder::new().prefix("ra-").tempdir().unwrap();
    let h = handler(dir.path());
    let mut p = profile(dir.path());
    p.uid += 1;
    let worker = h.bind_readiness_endpoint(&p).unwrap().start().unwrap();
    let err = GatewayReadiness::query(
        &p.socket,
        unsafe { libc::geteuid() },
        "t",
        C,
        None,
        &pair.hub,
    )
    .unwrap_err();
    assert!(
        !err.contains("readiness refused:"),
        "unauthorized caller received JSON"
    );
    drop(worker);
    assert!(!p.socket.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn serving_requires_pinned_enrolled_live_session() {
    let dir = tempfile::Builder::new()
        .prefix("binding-guard-")
        .tempdir()
        .unwrap();
    let h = handler(dir.path());
    let unenrolled = binding_support::Pair::new(1, false).await;
    assert!(h.begin_serving(&unenrolled.device).is_err());
    let pair = binding_support::Pair::new(1, true).await;
    assert!(h.begin_serving(&pair.hub).is_err());
    let foreign = binding_support::Pair::new(3, true).await;
    assert!(h.begin_serving(&foreign.device).is_err());
    let guard = h.begin_serving(&pair.device).unwrap();
    pair.connection.close(0u32.into(), b"fixture close");
    assert!(h.begin_serving(&pair.device).is_err());
    drop(guard);
}
