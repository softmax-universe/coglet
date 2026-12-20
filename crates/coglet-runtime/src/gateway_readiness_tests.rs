use super::*;

const C: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn empty_handler(root: &Path) -> DeviceHandler {
    let config = DeviceConfig {
        hub: iroh::SecretKey::from_bytes(&[71; 32]).public(),
        device: iroh::SecretKey::from_bytes(&[72; 32]).public(),
        wal_root: root.join("wal"),
        quarantine: root.join("quarantine"),
        catalog: json!([]),
        grants: json!({}),
        kill_switch: None,
        targets: BTreeMap::new(),
        adapter: None,
        profile: None,
    };
    let authority = Authority::open(root.join("authority.sqlite")).unwrap();
    DeviceHandler::new(
        config,
        authority,
        root.join("no-validator"),
        Arc::new(|| Some(100)),
    )
    .unwrap()
}

#[tokio::test]
async fn readiness_sample_distinguishes_map_contention_absence_and_poison() {
    let dir = tempfile::tempdir().unwrap();
    let handler = empty_handler(dir.path());
    let held = handler.inner.services.lock().unwrap();
    let started = Instant::now();
    assert_eq!(
        handler.gateway_readiness("private-target"),
        Err(SampleFailure::MapBusy)
    );
    assert!(
        started.elapsed() >= LOCK_WAIT,
        "a transient registry collision must receive the bounded acquisition window"
    );
    assert!(started.elapsed() < LOCK_WAIT + Duration::from_secs(2));
    drop(held);
    assert_eq!(
        handler.gateway_readiness("private-target"),
        Err(SampleFailure::TargetAbsent)
    );
    let other = handler.clone();
    assert!(
        std::thread::spawn(move || {
            let _held = other.inner.services.lock().unwrap();
            panic!("intentional synthetic mutex poisoning");
        })
        .join()
        .is_err()
    );
    assert_eq!(
        handler.gateway_readiness("private-target"),
        Err(SampleFailure::MapPoisoned)
    );
    let request = serde_json::to_vec(&json!({"version":2,"method":METHOD,
        "target":"private-target","challenge":C,"expect_instance":null}))
    .unwrap();
    assert_eq!(
        handler.readiness_reply("private-target", &request),
        failure("unavailable")
    );
}

#[tokio::test]
async fn clock_query_samples_open_service_without_wal_writes_and_fences_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let handler = empty_handler(dir.path());
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    let target = setup["manifest"]["id"].as_str().unwrap();
    let path = dir.path().join("clock-wal");
    let mut runtime = crate::RuntimeService::open(&path, &setup, 128).unwrap();
    runtime.supervised_now().unwrap();
    handler
        .inner
        .services
        .lock()
        .unwrap()
        .insert(target.into(), Arc::new(std::sync::Mutex::new(runtime)));
    let before = std::fs::read(&path).unwrap();
    let query = |instance: Option<&str>| {
        serde_json::to_vec(&json!({"version":2,"method":CLOCK_METHOD,
        "target":target,"challenge":C,"expect_instance":instance}))
        .unwrap()
    };
    // Exercise the actual framed server path, not only reply construction.
    let socket = dir.path().join("clock.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let metadata = std::fs::symlink_metadata(&socket).unwrap();
    let endpoint = ReadinessEndpoint {
        _ownership: ownership_lock(&socket, unsafe { libc::geteuid() }).unwrap(),
        listener,
        path: socket.clone(),
        inode: metadata.ino(),
        device: metadata.dev(),
        handler: handler.clone(),
        uid: unsafe { libc::geteuid() },
        target: target.into(),
    };
    let frame = query(None);
    let client = std::thread::spawn(move || {
        let mut stream = UnixStream::connect(socket).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        stream.write_all(&[frame, b"\n".to_vec()].concat()).unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    });
    let (stream, _) = endpoint.listener.accept().unwrap();
    serve_one(&endpoint, stream, Instant::now());
    let first = client.join().unwrap();
    assert_eq!(first["ok"], true);
    assert_eq!(first["runtime_id"], target);
    assert_eq!(first["challenge"], C);
    assert!(first["logical_us"].is_u64());
    assert!(first["continuous_us"].is_u64());
    assert!(
        first.get("gateway_origin").is_none(),
        "clock is not provider readiness"
    );
    let second = handler.readiness_reply(target, &query(first["daemon_instance"].as_str()));
    assert_eq!(second["instance"], first["instance"]);
    assert!(second["logical_us"].as_u64() >= first["logical_us"].as_u64());
    assert_eq!(
        std::fs::read(&path).unwrap(),
        before,
        "sampling never writes WAL"
    );
    assert_eq!(
        handler.readiness_reply("different-target", &query(None)),
        failure("permission_denied")
    );
    assert_eq!(
        handler.readiness_reply(target, &query(Some(&"b".repeat(64)))),
        failure("conflict")
    );
    // Reopen retained state: anchor is stable but live instance MUST change.
    handler.inner.services.lock().unwrap().remove(target);
    let recovered = crate::RuntimeService::open(&path, &setup, 128).unwrap();
    handler
        .inner
        .services
        .lock()
        .unwrap()
        .insert(target.into(), Arc::new(std::sync::Mutex::new(recovered)));
    let after = handler.readiness_reply(target, &query(None));
    assert_eq!(after["ok"], true);
    assert_eq!(after["anchor"], first["anchor"]);
    assert_ne!(after["instance"], first["instance"]);
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn readiness_lock_wait_observes_real_contention_then_reads_current_value() {
    use std::sync::{Mutex, mpsc};
    let lock = Arc::new(Mutex::new(7));
    let mut held = lock.lock().unwrap();
    let (observed_tx, observed_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let other = lock.clone();
    let worker = std::thread::spawn(move || {
        let mut first = true;
        let result = wait_for_lock(
            || {
                let result = other.try_lock();
                if first && matches!(&result, Err(std::sync::TryLockError::WouldBlock)) {
                    first = false;
                    observed_tx.send(()).unwrap();
                }
                result
            },
            Instant::now() + Duration::from_secs(2),
            SampleFailure::MapBusy,
            SampleFailure::MapPoisoned,
        )
        .map(|value| *value);
        done_tx.send(result).unwrap();
    });
    // Actual failed try_lock, not a sleep or a "thread started" signal.
    observed_rx.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(matches!(done_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    *held = 9;
    drop(held);
    assert_eq!(done_rx.recv_timeout(Duration::from_secs(2)).unwrap(), Ok(9));
    worker.join().unwrap();
}

#[test]
fn readiness_lock_wait_does_not_renew_exhausted_budget_or_hide_poison() {
    use std::sync::Mutex;
    let lock = Mutex::new(7);
    let mut attempted = false;
    let expired = Instant::now() - Duration::from_millis(1);
    let result = wait_for_lock(
        || {
            attempted = true;
            lock.try_lock()
        },
        expired,
        SampleFailure::ServiceBusy,
        SampleFailure::ServicePoisoned,
    );
    assert!(matches!(result, Err(SampleFailure::ServiceBusy)));
    assert!(
        !attempted,
        "the second lock cannot renew an exhausted budget"
    );
    let poisoned = Arc::new(Mutex::new(0));
    let other = poisoned.clone();
    assert!(
        std::thread::spawn(move || {
            let _held = other.lock().unwrap();
            panic!("intentional synthetic mutex poisoning");
        })
        .join()
        .is_err()
    );
    assert!(matches!(
        wait_for_lock(
            || poisoned.try_lock(),
            Instant::now() + LOCK_WAIT,
            SampleFailure::ServiceBusy,
            SampleFailure::ServicePoisoned,
        ),
        Err(SampleFailure::ServicePoisoned)
    ));
}

#[test]
fn readiness_diagnostic_reasons_do_not_expand_wire_disclosure() {
    use SampleFailure::*;
    let reasons = [
        MapBusy,
        MapPoisoned,
        TargetAbsent,
        ServiceBusy,
        ServicePoisoned,
        OriginAbsent,
        PolicyUnavailable,
        OriginConflict,
        IdentityAbsent,
        LifecycleUnavailable,
        ServingPoisoned,
        ServingAbsent,
        BindingUnavailable,
        OriginEncoding,
    ];
    let mut bits = 0usize;
    for reason in reasons {
        let bit = 1usize << (reason as usize);
        assert_eq!(bits & bit, 0, "each diagnostic has a unique bounded bit");
        bits |= bit;
        let expected = if reason == OriginConflict {
            "conflict"
        } else {
            "unavailable"
        };
        assert_eq!(failure(reason.wire_code()), failure(expected));
    }
}

#[test]
fn reply_binding_rejects_wrong_challenge_target_instance_and_unknown_members() {
    let pin = json!({"trace_id":"11".repeat(16),"coglet":"t","code_hash":"a".repeat(64),
        "manifest_hash":"b".repeat(64),"code_tree_hash":"c".repeat(40)});
    let good = json!({"version":2,"ok":true,"challenge":C,"daemon_instance":"d".repeat(64),
        "session_epoch":"e".repeat(64),"session_binding":"f".repeat(64),"target":"t","lifecycle":"running","gateway_origin":pin});
    let parse = |v: &Value, c: &str, t: &str, i: Option<&str>| {
        GatewayReadiness::parse(&serde_json::to_vec(v).unwrap(), t, c, i)
    };
    let ok = parse(&good, C, "t", None).unwrap();
    assert_eq!(ok.gateway_origin.coglet, "t");
    assert!(parse(&good, &"b".repeat(64), "t", None).is_err());
    assert!(parse(&good, C, "u", None).is_err());
    assert!(parse(&good, C, "t", Some(&"f".repeat(64))).is_err());
    let mut extra = good.clone();
    extra["extra"] = json!(1);
    assert!(parse(&extra, C, "t", None).is_err());
    let mut stopped = good.clone();
    stopped["lifecycle"] = json!("stopped");
    assert!(parse(&stopped, C, "t", None).is_err());
    assert!(parse(&failure("unavailable"), C, "t", None).is_err());
    let mut other = ok.clone();
    other.gateway_origin.code_hash = "0".repeat(64);
    assert!(other.require_origin(&ok.gateway_origin).is_err());
    assert!(ok.require_origin(&ok.gateway_origin).is_ok());
}
