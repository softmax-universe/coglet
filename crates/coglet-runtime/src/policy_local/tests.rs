use super::*;

const VECTORS: &str = include_str!("../../tests/vectors/policy_local_frames.json");
const COMMIT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[test]
fn shared_frame_vectors() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let mut valid = 0;
    let mut invalid = 0;
    for vector in vectors["vectors"].as_array().unwrap() {
        let name = vector["name"].as_str().unwrap();
        let frame = vector["frame"].as_str().unwrap();
        let outcome = parse_request(frame.as_bytes());
        if vector["valid"].as_bool().unwrap() {
            valid += 1;
            let request = outcome.unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(request.method.as_str(), vector["method"], "{name}");
        } else {
            invalid += 1;
            assert!(outcome.is_err(), "{name} must be rejected");
        }
    }
    assert!(valid >= 5 && invalid >= 14, "{valid}/{invalid}");
    // Over-size frames are generated, not stored.
    let pad = "x".repeat(MAX_FRAME);
    assert!(parse_request(format!("{{\"a\":\"{pad}\"}}").as_bytes()).is_err());
}

/// ADR-0043 shared vectors: the reserved endpoint dispatches only revoke.
#[test]
fn shared_reserved_endpoint_vectors() {
    struct Count(std::sync::atomic::AtomicUsize);
    impl LocalOps for Count {
        fn daemon_instance(&self) -> &str {
            "inst"
        }
        fn call(
            &self,
            _: &PrincipalBinding,
            request: &Request,
        ) -> std::result::Result<Value, &'static str> {
            assert_eq!(request.method, Method::RevokeOutputLease);
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(json!({}))
        }
    }
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let (mut dispatched, mut refused) = (0, 0);
    for vector in vectors["reserved_endpoint"].as_array().unwrap() {
        let name = vector["name"].as_str().unwrap();
        let frame = vector["frame"].as_str().unwrap();
        // The peer holds exactly the binding the frame names, unless the
        // vector gives the configured binding (forged-binding cases).
        let mut profile = profile(7);
        let configured = match vector.get("configured") {
            Some(configured) => Some(configured.clone()),
            None => serde_json::from_str::<Value>(frame).ok(),
        };
        if let Some(Value::Object(sent)) = configured {
            let binding = &mut profile.principals[0];
            binding.ticket = sent
                .get("ticket")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if let Some(actor) = sent.get("actor").and_then(Value::as_str) {
                binding.actor = actor.into();
            }
            if let Some(target) = sent.get("target").and_then(Value::as_str) {
                binding.target = target.into();
            }
        }
        let ops = Count(Default::default());
        let reply = handle_emergency_frame(&profile, &ops, 7, frame.as_bytes());
        let calls = ops.0.load(std::sync::atomic::Ordering::SeqCst);
        if vector["expect"] == "dispatch" {
            dispatched += 1;
            assert_eq!(reply["ok"], true, "{name}: {reply}");
            assert_eq!(calls, 1, "{name}");
        } else {
            refused += 1;
            assert_eq!(reply["ok"], false, "{name}: {reply}");
            assert_eq!(reply["error"]["code"], vector["expect"], "{name}");
            assert_eq!(calls, 0, "{name}: dispatched on the reserved endpoint");
        }
        assert_eq!(
            reply["nonce"].is_string(),
            vector["nonce_echoed"].as_bool().unwrap(),
            "{name}: {reply}"
        );
    }
    assert!(dispatched >= 1 && refused >= 16, "{dispatched}/{refused}");
}

fn profile(uid: u32) -> ProducerProfile {
    ProducerProfile {
        socket: PathBuf::from("/tmp/unused"),
        principals: vec![PrincipalBinding {
            principal: "operator".into(),
            uid,
            actor: "actor-1".into(),
            target: "coglet.one".into(),
            ticket: Some("ticket-1".into()),
            stop: StopPlan {
                actor: "stop-actor".into(),
                ticket: None,
                operation_id: "a".repeat(32),
                params: json!({}),
            },
        }],
    }
}
fn frame(mutate: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut value = json!({"version":1,"method":"revoke_output_lease","nonce":"n-1",
        "principal":"operator","actor":"actor-1","target":"coglet.one",
        "ticket":"ticket-1","params":{}});
    mutate(&mut value);
    serde_json::to_vec(&value).unwrap()
}
struct Echo;
impl LocalOps for Echo {
    fn daemon_instance(&self) -> &str {
        "inst"
    }
    fn call(&self, b: &PrincipalBinding, r: &Request) -> std::result::Result<Value, &'static str> {
        assert_eq!(b.principal, r.principal);
        Ok(json!({"seen":r.method.as_str(),"commit":COMMIT}))
    }
}

#[test]
fn binding_mismatch_is_refused_before_effect_or_disclosure() {
    let profile = profile(1000);
    for (label, line, uid) in [
        ("wrong uid", frame(|_| {}), 1001),
        (
            "unknown principal",
            frame(|v| v["principal"] = json!("root")),
            1000,
        ),
        (
            "wrong actor",
            frame(|v| v["actor"] = json!("actor-2")),
            1000,
        ),
        (
            "wrong target",
            frame(|v| v["target"] = json!("coglet.two")),
            1000,
        ),
        (
            "wrong ticket",
            frame(|v| v["ticket"] = json!("ticket-2")),
            1000,
        ),
        ("absent ticket", frame(|v| v["ticket"] = Value::Null), 1000),
    ] {
        let (reply, close) = handle_frame(&profile, &Echo, uid, &mut BTreeSet::new(), &line);
        assert_eq!(reply["ok"], false, "{label}");
        assert_eq!(reply["error"]["code"], "permission_denied", "{label}");
        assert_eq!(reply["nonce"], Value::Null, "{label}: no echo before auth");
        assert!(reply.get("actor").is_none() && reply.get("result").is_none());
        assert!(close, "{label}");
    }
    let (reply, close) = handle_frame(&profile, &Echo, 1000, &mut BTreeSet::new(), &frame(|_| {}));
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["nonce"], "n-1");
    assert_eq!(reply["daemon_instance"], "inst");
    assert_eq!(reply["actor"], "actor-1");
    assert!(!close);
}

#[test]
fn repeated_nonce_on_one_connection_is_rejected() {
    let profile = profile(1000);
    let mut seen = BTreeSet::new();
    assert_eq!(
        handle_frame(&profile, &Echo, 1000, &mut seen, &frame(|_| {})).0["ok"],
        true
    );
    let (reply, close) = handle_frame(&profile, &Echo, 1000, &mut seen, &frame(|_| {}));
    assert_eq!(reply["error"]["code"], "invalid_argument");
    assert!(close);
}

#[test]
fn profile_validation_rejects_ambiguity() {
    let mut targets = BTreeMap::new();
    targets.insert(
        "coglet.one".to_owned(),
        serde_json::from_value::<crate::TargetPin>(
            json!({"grant_generation":1,"delegation_generation":1}),
        )
        .unwrap(),
    );
    let ok = profile(1000);
    ok.validate(&targets).unwrap();
    let mut bad = ok.clone();
    bad.socket = PathBuf::from("relative.sock");
    assert!(bad.validate(&targets).is_err());
    let mut bad = ok.clone();
    bad.principals.push(bad.principals[0].clone());
    assert!(bad.validate(&targets).is_err(), "duplicate principal");
    let mut bad = ok.clone();
    bad.principals[0].target = "unpinned".into();
    assert!(bad.validate(&targets).is_err());
    let mut bad = ok.clone();
    bad.principals[0].stop.operation_id = "not valid!".into();
    assert!(bad.validate(&targets).is_err());
    let mut bad = ok;
    bad.principals.clear();
    assert!(bad.validate(&targets).is_err());
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod socket {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;
    use std::time::Duration;

    fn euid() -> u32 {
        // SAFETY: geteuid has no preconditions.
        unsafe { libc::geteuid() }
    }
    fn start(uid: u32) -> (tempfile::TempDir, PathBuf) {
        start_with(uid, Arc::new(Echo))
    }
    fn start_with(uid: u32, ops: Arc<dyn LocalOps>) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("p").join("producer.sock");
        let mut profile = profile(uid);
        profile.socket = socket.clone();
        unix::LocalListener::bind(Arc::new(profile), ops)
            .unwrap()
            .start()
            .unwrap();
        (dir, socket)
    }
    fn sibling(socket: &std::path::Path) -> PathBuf {
        PathBuf::from(format!("{}.revoke", socket.display()))
    }
    #[test]
    fn connection_workers_clear_inherited_nonblocking() {
        use std::os::fd::AsRawFd;
        let (stream, _peer) = UnixStream::pair().unwrap();
        // Reproduce Darwin accept inheritance even on Linux.
        stream.set_nonblocking(true).unwrap();
        let flags = |stream: &UnixStream| {
            // SAFETY: F_GETFL only reads flags from this live descriptor.
            let flags = unsafe { libc::fcntl(stream.as_raw_fd(), libc::F_GETFL) };
            assert!(flags >= 0);
            flags
        };
        assert_ne!(flags(&stream) & libc::O_NONBLOCK, 0);
        let stream = unix::blocking_connection(stream).unwrap();
        assert_eq!(flags(&stream) & libc::O_NONBLOCK, 0);
    }

    #[test]
    fn owned_retirement_drains_both_lanes_before_releasing_ops() {
        struct Held {
            entered: std::sync::mpsc::Sender<()>,
            release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
        }
        impl LocalOps for Held {
            fn daemon_instance(&self) -> &str {
                "inst"
            }
            fn call(
                &self,
                _: &PrincipalBinding,
                _: &Request,
            ) -> std::result::Result<Value, &'static str> {
                self.entered.send(()).unwrap();
                self.release.lock().unwrap().recv().unwrap();
                Ok(json!({}))
            }
        }
        for emergency in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let socket = dir.path().join("p/s");
            let mut profile = profile(euid());
            profile.socket = socket.clone();
            let profile = Arc::new(profile);
            let (entered, ready) = std::sync::mpsc::channel();
            let (release, wait) = std::sync::mpsc::channel();
            let ops = Arc::new(Held {
                entered,
                release: std::sync::Mutex::new(wait),
            });
            let weak = Arc::downgrade(&ops);
            let workers = unix::LocalListener::bind(profile.clone(), ops.clone())
                .unwrap()
                .start_owned()
                .unwrap();
            drop(ops);
            let mut stream = UnixStream::connect(if emergency {
                sibling(&socket)
            } else {
                socket.clone()
            })
            .unwrap();
            let mut request: Value = serde_json::from_slice(&frame(|_| {})).unwrap();
            if emergency {
                request["method"] = json!("revoke_output_lease");
                request["params"] = json!({});
            }
            writeln!(stream, "{}", request).unwrap();
            ready.recv_timeout(Duration::from_secs(3)).unwrap();
            let (done, finished) = std::sync::mpsc::channel();
            let retiring = std::thread::spawn(move || done.send(workers.retire()).unwrap());
            assert!(
                finished.recv_timeout(Duration::from_millis(50)).is_err(),
                "active callback must hold retirement"
            );
            assert!(weak.upgrade().is_some());
            // Close the ordinary persistent connection after releasing its
            // callback; retirement may not detach it to claim success.
            drop(stream);
            release.send(()).unwrap();
            finished
                .recv_timeout(Duration::from_secs(3))
                .unwrap()
                .unwrap();
            retiring.join().unwrap();
            assert!(weak.upgrade().is_none());
            assert!(!socket.exists() && !sibling(&socket).exists());
            unix::LocalListener::bind(profile, Arc::new(Echo))
                .unwrap()
                .start_owned()
                .unwrap()
                .retire()
                .unwrap();
        }
    }
    /// Counts dispatched calls; `hold` keeps every call blocked until released.
    #[derive(Default)]
    struct Counting {
        calls: std::sync::atomic::AtomicUsize,
        hold: std::sync::Mutex<()>,
    }
    impl LocalOps for Counting {
        fn daemon_instance(&self) -> &str {
            "inst"
        }
        fn call(
            &self,
            _: &PrincipalBinding,
            r: &Request,
        ) -> std::result::Result<Value, &'static str> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if r.method != Method::RevokeOutputLease {
                drop(self.hold.lock().unwrap());
            }
            Ok(json!({"seen":r.method.as_str()}))
        }
    }
    /// The server closed without any reply (dropped, refused or timed out).
    fn closed_without_reply(stream: UnixStream) -> bool {
        let mut line = String::new();
        matches!(BufReader::new(stream).read_line(&mut line), Ok(0) | Err(_)) && line.is_empty()
    }
    /// The server neither replied to nor closed this connection yet.
    fn still_held(stream: &UnixStream) -> bool {
        use std::os::fd::AsRawFd;
        let mut byte = 0u8;
        // SAFETY: an open socket and one writable byte; non-blocking peek.
        let n = unsafe {
            libc::recv(
                stream.as_raw_fd(),
                std::ptr::from_mut(&mut byte).cast(),
                1,
                libc::MSG_PEEK | libc::MSG_DONTWAIT,
            )
        };
        n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock
    }

    /// Unit/transport control for ADR-0043 (mock `LocalOps`); the real-daemon
    /// proof is `emergency_output_revoke_survives_ordinary_admission_saturation`.
    #[test]
    fn reserved_lane_admits_revoke_while_ordinary_pool_is_saturated() {
        let ops = Arc::new(Counting::default());
        let (_dir, socket) = start_with(euid(), ops.clone());
        let held = ops.hold.lock().unwrap();
        // 8 authenticated operations blocked inside LocalOps, 4 idle and 4
        // partial-frame connections: all 16 ordinary slots.
        let mut blockers = vec![];
        for i in 0..8 {
            let mut stream = UnixStream::connect(&socket).unwrap();
            let mut line = frame(|v| {
                v["method"] = json!("reconcile_emergency_stop");
                v["nonce"] = json!(format!("b{i}"));
            });
            line.push(b'\n');
            stream.write_all(&line).unwrap();
            blockers.push(stream);
        }
        for i in 0..8 {
            let mut stream = UnixStream::connect(&socket).unwrap();
            if i % 2 == 0 {
                stream.write_all(b"{\"version\":1,").unwrap();
            }
            blockers.push(stream);
        }
        while ops.calls.load(std::sync::atomic::Ordering::SeqCst) < 8 {
            std::thread::yield_now();
        }
        // Occupancy is proven by the 17th ordinary connection being dropped.
        let dropped = |socket: &PathBuf| {
            let mut stream = UnixStream::connect(socket).unwrap();
            let _ = stream.write_all(&frame(|v| v["nonce"] = json!("x")));
            let _ = stream.write_all(b"\n");
            closed_without_reply(stream)
        };
        assert!(dropped(&socket), "ordinary pool was not saturated");
        let reply = exchange(&sibling(&socket), &frame(|_| {})).unwrap();
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["result"]["seen"], "revoke_output_lease");
        assert!(
            dropped(&socket),
            "ordinary pool freed before revoke returned"
        );
        assert_eq!(ops.calls.load(std::sync::atomic::Ordering::SeqCst), 9);
        drop(held);
    }

    #[test]
    fn reserved_lane_is_revoke_only_bounded_and_reclaims_slots() {
        let ops = Arc::new(Counting::default());
        let (_dir, socket) = start_with(euid(), ops.clone());
        let lane = sibling(&socket);
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&lane).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        for method in [
            "attest_applied",
            "observe_health",
            "enable_output_lease",
            "reconcile_emergency_stop",
        ] {
            let pins = json!({"generation":1,"commit":COMMIT,"executable_sha256":"b".repeat(64)});
            let reply = exchange(
                &lane,
                &frame(|v| {
                    v["method"] = json!(method);
                    v["params"] = match method {
                        "reconcile_emergency_stop" => json!({}),
                        "enable_output_lease" => {
                            let mut p = pins.clone();
                            p["daemon_instance"] = json!("c".repeat(64));
                            p
                        }
                        _ => pins.clone(),
                    };
                }),
            )
            .unwrap();
            assert_eq!(reply["error"]["code"], "invalid_argument", "{method}");
            assert_eq!(reply["nonce"], "n-1", "{method}: authenticated refusal");
        }
        for forged in [
            frame(|v| v["actor"] = json!("actor-2")),
            frame(|v| v["ticket"] = Value::Null),
            frame(|v| v["principal"] = json!("root")),
        ] {
            let reply = exchange(&lane, &forged).unwrap();
            assert_eq!(reply["error"]["code"], "permission_denied");
            assert_eq!(reply["nonce"], Value::Null);
        }
        let reply = exchange(&lane, &frame(|v| v["extra"] = json!(1))).unwrap();
        assert_eq!(reply["error"]["code"], "invalid_argument");
        let reply = exchange(&lane, &vec![b'x'; MAX_FRAME + 10]).unwrap();
        assert_eq!(reply["error"]["code"], "resource_exhausted");
        assert_eq!(
            ops.calls.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "nothing above may reach LocalOps"
        );
        // One request per connection: a second frame is never answered.
        let mut stream = UnixStream::connect(&lane).unwrap();
        let mut two = frame(|_| {});
        two.push(b'\n');
        two.extend(frame(|v| v["nonce"] = json!("n-2")));
        two.push(b'\n');
        let _ = stream.write_all(&two);
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&line).unwrap()["nonce"],
            "n-1"
        );
        line.clear();
        assert!(matches!(reader.read_line(&mut line), Ok(0) | Err(_)) && line.is_empty());
        assert_eq!(ops.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        // Four idle/partial connections exhaust the reserved pool: the fifth
        // is closed, never queued and never moved to the ordinary pool.
        // A worker replies, closes and only then releases its slot; reading
        // the reply or the close does not wait for that release. So a slot
        // of an exchange above may still be taken when the holders connect;
        // the accept loop then closes one holder at once and admits the
        // fifth. Accepts are serial, so a round whose four holders are all
        // still connected after the fifth's outcome had all four slots held
        // when the fifth was admitted or refused. Only such a round is
        // judged; a holder closed during setup makes the round invalid.
        let (started, idle) = (0..50)
            .find_map(|_| {
                let calls = ops.calls.load(std::sync::atomic::Ordering::SeqCst);
                let started = std::time::Instant::now();
                let mut idle = vec![];
                let mut valid = true;
                for i in 0..4 {
                    let mut stream = UnixStream::connect(&lane).unwrap();
                    // Set now: macOS refuses socket options once the peer closed.
                    valid &= stream
                        .set_read_timeout(Some(std::time::Duration::from_secs(8)))
                        .is_ok();
                    if i % 2 == 0 {
                        valid &= stream.write_all(b"{\"version\":1,").is_ok();
                    }
                    idle.push(stream);
                }
                let mut fifth = UnixStream::connect(&lane).unwrap();
                let _ = fifth.write_all(&frame(|_| {}));
                let _ = fifth.write_all(b"\n");
                let dropped = closed_without_reply(fifth);
                if !valid || !idle.iter().all(still_held) {
                    drop(idle);
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    return None;
                }
                assert!(dropped, "reserved pool is unbounded");
                assert_eq!(ops.calls.load(std::sync::atomic::Ordering::SeqCst), calls);
                Some((started, idle))
            })
            .expect("no round in which all four holders were admitted");
        // Each holder is closed at the 3 s request deadline without a reply,
        // which reclaims its slot for a subsequent valid revoke.
        for stream in idle {
            assert!(closed_without_reply(stream));
        }
        assert!(started.elapsed() >= std::time::Duration::from_millis(2900));
        let reply = (0..50)
            .find_map(|_| {
                let reply = exchange(&lane, &frame(|_| {}));
                if reply.is_none() {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                reply
            })
            .expect("slots reclaimed after the deadline");
        assert_eq!(reply["ok"], true, "{reply}");
    }

    #[test]
    fn listener_pair_binds_both_or_neither() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("p").join("producer.sock");
        let lane = sibling(&socket);
        let mut p = profile(euid());
        p.socket = socket.clone();
        let p = Arc::new(p);
        let bind = || unix::LocalListener::bind(p.clone(), Arc::new(Echo));
        // Live sibling: refused in preflight, nothing of ours is created and
        // the live listener is untouched.
        std::fs::create_dir(socket.parent().unwrap()).unwrap();
        std::fs::set_permissions(
            socket.parent().unwrap(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let live = std::os::unix::net::UnixListener::bind(&lane).unwrap();
        assert!(bind().is_err());
        assert!(!socket.exists() && lane.exists());
        UnixStream::connect(&lane).unwrap();
        drop(live);
        // Non-socket sibling: refused, left byte-identical.
        std::fs::remove_file(&lane).unwrap();
        std::fs::write(&lane, b"keep").unwrap();
        assert!(bind().is_err());
        assert!(!socket.exists());
        assert_eq!(std::fs::read(&lane).unwrap(), b"keep");
        std::fs::remove_file(&lane).unwrap();
        // A stale pair (SIGKILL leftovers) is replaced; a live pair never is.
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        drop(std::os::unix::net::UnixListener::bind(&lane).unwrap());
        let pair = bind().unwrap();
        assert!(socket.exists() && lane.exists());
        assert!(bind().is_err(), "a live pair is never displaced");
        drop(pair);
        assert!(
            !socket.exists() && !lane.exists(),
            "own sockets are unlinked"
        );
        // Second-bind failure after a passed preflight (the sibling appears
        // in between): exactly the two `bind_one` steps of `bind`. The first
        // socket made here is unlinked; the foreign path is untouched.
        let first = unix::bind_one(socket.clone(), false).unwrap();
        std::fs::write(&lane, b"raced").unwrap();
        assert!(unix::bind_one(lane.clone(), false).is_err());
        drop(first);
        assert!(!socket.exists());
        assert_eq!(std::fs::read(&lane).unwrap(), b"raced");
        std::fs::remove_file(&lane).unwrap();
        // Suffix-length overflow: the ordinary path alone fits, the sibling
        // does not. Startup fails; no listener is created or truncated.
        // SAFETY: plain old data; only the field size is read.
        let bound = unsafe { std::mem::zeroed::<libc::sockaddr_un>() }
            .sun_path
            .len();
        let base = dir.path().join("p");
        let fill = bound - 1 - base.as_os_str().len() - 1;
        let long = base.join("s".repeat(fill));
        assert_eq!(long.as_os_str().len(), bound - 1);
        let mut q = profile(euid());
        q.socket = long.clone();
        assert!(unix::LocalListener::bind(Arc::new(q), Arc::new(Echo)).is_err());
        assert!(!long.exists());
        assert_eq!(std::fs::read_dir(&base).unwrap().count(), 0);
    }
    fn exchange(socket: &PathBuf, raw: &[u8]) -> Option<Value> {
        let mut stream = UnixStream::connect(socket).unwrap();
        // The server may legitimately close before reading everything.
        let _ = stream.write_all(raw);
        let _ = stream.write_all(b"\n");
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).ok()?;
        serde_json::from_str(&line).ok()
    }

    #[test]
    fn real_socket_authenticates_peer_uid_and_closes_frames() {
        let (_dir, socket) = start(euid());
        let reply = exchange(&socket, &frame(|_| {})).unwrap();
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["result"]["seen"], "revoke_output_lease");
        // Duplicate key, unknown field, wrong version: refused, no effect.
        for raw in [
            br#"{"version":1,"version":1,"method":"revoke_output_lease","nonce":"n","principal":"operator","actor":"actor-1","target":"coglet.one","ticket":"ticket-1","params":{}}"#.to_vec(),
            frame(|v| v["extra"] = json!(1)),
            frame(|v| v["version"] = json!(2)),
        ] {
            let reply = exchange(&socket, &raw).unwrap();
            assert_eq!(reply["error"]["code"], "invalid_argument");
        }
        // Oversized line.
        let reply = exchange(&socket, &vec![b'x'; MAX_FRAME + 10]).unwrap();
        assert_eq!(reply["error"]["code"], "resource_exhausted");
        // Socket is owner-only.
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn real_socket_refuses_unconfigured_peer_uid_without_reply() {
        let (_dir, socket) = start(euid().wrapping_add(1));
        // The peer (this process) is not a configured UID: nothing is read.
        assert!(exchange(&socket, &frame(|_| {})).is_none());
    }

    #[test]
    fn stale_socket_is_replaced_but_live_listener_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("p").join("producer.sock");
        let mut p = profile(euid());
        p.socket = socket.clone();
        let p = Arc::new(p);
        let first = unix::LocalListener::bind(p.clone(), Arc::new(Echo)).unwrap();
        assert!(unix::LocalListener::bind(p.clone(), Arc::new(Echo)).is_err());
        drop(first);
        // Simulate SIGKILL: a bound-then-closed socket file remains.
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        assert!(socket.exists());
        unix::LocalListener::bind(p, Arc::new(Echo)).unwrap();
    }
}
