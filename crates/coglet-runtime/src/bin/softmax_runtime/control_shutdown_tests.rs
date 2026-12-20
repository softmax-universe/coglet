use super::*;

pub(super) fn service() -> (tempfile::TempDir, Arc<Mutex<RuntimeService>>) {
    let dir = tempfile::tempdir().unwrap();
    let cases: serde_json::Value =
        serde_json::from_str(include_str!("../../../../../conformance/abi/cases.json")).unwrap();
    let setup = &cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"];
    let service = RuntimeService::open(&dir.path().join("shutdown.wal"), setup, 128).unwrap();
    (dir, Arc::new(Mutex::new(service)))
}

#[test]
fn control_eof_and_error_wait_for_coordinator_before_exit() {
    for malformed in [false, true] {
        let (_dir, service) = service();
        let (mut app, runtime) = UnixStream::pair().unwrap();
        runtime.set_nonblocking(true).unwrap();
        let stop_native = service.lock().unwrap().native_shutdown_trigger();
        let held = service.lock().unwrap();
        let shared = service.clone();
        let (done, exited) = std::sync::mpsc::channel();
        let server = thread::spawn(move || {
            done.send(serve(runtime, shared, None, None, stop_native))
                .unwrap()
        });
        if malformed {
            app.write_all(&[0, 0, 0, 1, b'?']).unwrap();
        } else {
            drop(app);
        }
        assert!(
            matches!(
                exited.recv_timeout(Duration::from_millis(40)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ),
            "control exit must not bypass coordinator reconciliation"
        );
        drop(held);
        let outcome = exited.recv_timeout(Duration::from_secs(2)).unwrap();
        if malformed {
            assert_eq!(outcome.unwrap_err(), "invalid app control command");
        } else {
            outcome.unwrap();
        }
        assert!(service.lock().unwrap().begin_native_shutdown());
        server.join().unwrap();
    }
}

#[test]
fn contended_shutdown_timeout_is_bounded_and_does_not_rewrite_wal() {
    let (dir, service) = service();
    let before = std::fs::read(dir.path().join("shutdown.wal")).unwrap();
    let stop_native = service.lock().unwrap().native_shutdown_trigger();
    let held = service.lock().unwrap();
    let shared = service.clone();
    let start = Instant::now();
    stop_native();
    let result = thread::spawn(move || drain_native(&shared, Duration::from_millis(30)))
        .join()
        .unwrap();
    assert!(result.unwrap_err().contains("outcome may be unknown"));
    assert!(start.elapsed() < Duration::from_secs(1));
    assert_eq!(
        std::fs::read(dir.path().join("shutdown.wal")).unwrap(),
        before
    );
    drop(held);
    drain_native(&service, Duration::from_millis(30)).unwrap();
}

#[test]
fn control_error_reports_drain_timeout_without_hiding_unknown_outcome() {
    let (_dir, service) = service();
    let (mut app, runtime) = UnixStream::pair().unwrap();
    runtime.set_nonblocking(true).unwrap();
    let stop_native = service.lock().unwrap().native_shutdown_trigger();
    let held = service.lock().unwrap();
    let shared = service.clone();
    let server = thread::spawn(move || serve(runtime, shared, None, None, stop_native));
    app.write_all(&[0, 0, 0, 1, b'?']).unwrap();
    let error = server.join().unwrap().unwrap_err();
    assert!(error.contains("invalid app control command"));
    assert!(error.contains("outcome may be unknown"));
    drop(held);
}

#[test]
fn sigterm_runs_the_same_bounded_drain() {
    const CHILD: &str = "COGLET_SHUTDOWN_SIGNAL_TEST";
    if std::env::var_os(CHILD).is_some() {
        let (_dir, service) = service();
        let (_app, runtime) = UnixStream::pair().unwrap();
        runtime.set_nonblocking(true).unwrap();
        assert_ne!(
            unsafe { libc::signal(libc::SIGTERM, terminate as *const () as libc::sighandler_t) },
            libc::SIG_ERR
        );
        let stop_native = service.lock().unwrap().native_shutdown_trigger();
        let held = service.lock().unwrap();
        let shared = service.clone();
        let (done, exited) = std::sync::mpsc::channel();
        let server = thread::spawn(move || {
            done.send(serve(runtime, shared, None, None, stop_native))
                .unwrap()
        });
        assert_eq!(unsafe { libc::raise(libc::SIGTERM) }, 0);
        assert!(matches!(
            exited.recv_timeout(Duration::from_millis(40)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        drop(held);
        exited
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap();
        server.join().unwrap();
        return;
    }
    // Isolate the process-global termination flag and signal handler from parallel tests.
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "control::shutdown_tests::sigterm_runs_the_same_bounded_drain",
        ])
        .env(CHILD, "1")
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("signal shutdown hung");
        }
        thread::sleep(Duration::from_millis(10));
    }
}
