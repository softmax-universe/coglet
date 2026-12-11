use super::*;

fn attach(app: &mut UnixStream) {
    app.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut request = vec![b'A'];
    request.extend(
        serde_json::to_vec(&serde_json::json!({
            "surface": format!("surface:{}", "a".repeat(64)),
            "owner": format!("coglet:{}", "b".repeat(64)),
            "operations": ["mcp.accounts"], "catalog_pin": "0".repeat(64),
            "deadline_ns": 1, "socket": "/unused/mcp.sock", "token": vec![0; 32]
        }))
        .unwrap(),
    );
    app.write_all(&(request.len() as u32).to_be_bytes())
        .unwrap();
    app.write_all(&request).unwrap();
    let mut reply = [0];
    app.read_exact(&mut reply).unwrap();
    assert_eq!(reply, [ATTACHED]);
}

#[test]
fn attached_driver_teardown_cannot_precede_entry_fence_and_drain() {
    for malformed in [false, true] {
        let (mut app, mut runtime) = UnixStream::pair().unwrap();
        runtime.set_nonblocking(true).unwrap();
        let fenced = Arc::new(AtomicBool::new(false));
        let drained = Arc::new(AtomicBool::new(false));
        let (seen, observed) = std::sync::mpsc::channel();
        let server = thread::spawn(move || {
            let entry_fence = fenced.clone();
            let original_return = drained.clone();
            supervise_shutdown(
                &mut runtime,
                move |_| {
                    let fenced = fenced.clone();
                    let drained = drained.clone();
                    let seen = seen.clone();
                    Driver::start(
                        Instant::now() + Duration::from_secs(5),
                        move |socket, ready| {
                            ready.store(true, Ordering::Release);
                            while !socket.lock().unwrap().cancelled {
                                thread::sleep(Duration::from_millis(1));
                            }
                            seen.send((
                                fenced.load(Ordering::Acquire),
                                drained.load(Ordering::Acquire),
                            ))
                            .unwrap();
                        },
                    )
                },
                || panic!("unexpected clock"),
                |_, _, _| panic!("unexpected Work query"),
                || {
                    entry_fence.store(true, Ordering::Release);
                    original_return.store(true, Ordering::Release);
                    Ok(())
                },
            )
        });
        attach(&mut app);
        if malformed {
            app.write_all(&[0, 0, 0, 1, b'?']).unwrap();
        } else {
            drop(app);
        }
        let result = server.join().unwrap();
        assert_eq!(result.is_err(), malformed);
        assert_eq!(
            observed.recv_timeout(Duration::from_secs(1)).unwrap(),
            (true, true)
        );
    }
}

#[test]
fn attached_approval_is_revoked_before_reconciliation_grace() {
    for malformed in [false, true] {
        let (_dir, service) = super::shutdown_tests::service();
        let binding = SurfaceBinding::new(
            format!("surface:{}", "a".repeat(64)),
            vec![format!("coglet:{}", "b".repeat(64))],
        )
        .unwrap();
        let (approval, revoker) =
            coglet_runtime::mcp_connector::NativeMcpApproval::from_trusted_supervisor(
                binding,
                &["mcp.accounts"],
                Duration::from_secs(5),
            )
            .unwrap();
        let (mut app, mut runtime) = UnixStream::pair().unwrap();
        runtime.set_nonblocking(true).unwrap();
        let server = thread::spawn(move || {
            let mut revoker = Some(revoker);
            supervise_shutdown(
                &mut runtime,
                move |_| {
                    let revoker = revoker.take().unwrap();
                    Driver::start(
                        Instant::now() + Duration::from_secs(5),
                        move |socket, ready| {
                            socket.lock().unwrap().revoker = Some(revoker);
                            ready.store(true, Ordering::Release);
                            while !socket.lock().unwrap().cancelled {
                                thread::sleep(Duration::from_millis(1));
                            }
                        },
                    )
                },
                || panic!("unexpected clock"),
                |_, _, _| panic!("unexpected Work query"),
                || {
                    assert_eq!(
                        approval
                            .check_runtime(&service.lock().unwrap())
                            .unwrap_err(),
                        "native MCP approval revoked"
                    );
                    Ok(())
                },
            )
        });
        attach(&mut app);
        if malformed {
            app.write_all(&[0, 0, 0, 1, b'?']).unwrap();
        } else {
            drop(app);
        }
        assert_eq!(server.join().unwrap().is_err(), malformed);
    }
}

#[test]
fn sigterm_during_in_loop_reap_cannot_bypass_shutdown_grace() {
    const PROBE: &str = "COGLET_REAP_SIGNAL_MARKER";
    if let Some(marker) = std::env::var_os(PROBE) {
        assert_ne!(
            unsafe { libc::signal(libc::SIGTERM, terminate as *const () as libc::sighandler_t) },
            libc::SIG_ERR
        );
        let (mut app, mut runtime) = UnixStream::pair().unwrap();
        runtime.set_nonblocking(true).unwrap();
        let peer = thread::spawn(move || {
            attach(&mut app);
            app.write_all(&[0, 0, 0, 1, b'D']).unwrap();
            let mut reply = [0];
            let _ = app.read(&mut reply);
        });
        let _ = supervise_shutdown(
            &mut runtime,
            |_| {
                Driver::start(Instant::now() + Duration::from_secs(5), |socket, ready| {
                    ready.store(true, Ordering::Release);
                    while !socket.lock().unwrap().cancelled {
                        thread::sleep(Duration::from_millis(1));
                    }
                    // Cancellation proves the in-loop Disable reap has started.
                    assert_eq!(unsafe { libc::raise(libc::SIGTERM) }, 0);
                    loop {
                        thread::park();
                    }
                })
            },
            || panic!("unexpected clock"),
            |_, _, _| panic!("unexpected Work query"),
            || {
                assert!(STOPPING.load(Ordering::Relaxed));
                let (_dir, service) = super::shutdown_tests::service();
                let trigger = service.lock().unwrap().native_shutdown_trigger();
                trigger();
                drain_native(&service, Duration::from_millis(500)).unwrap();
                std::fs::write(marker, b"native fence and drain after in-loop SIGTERM").unwrap();
                Ok(())
            },
        );
        peer.join().unwrap();
        panic!("stuck driver did not force exit");
    }
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("drain-before-force-exit");
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "control::driver_shutdown_tests::sigterm_during_in_loop_reap_cannot_bypass_shutdown_grace"])
        .env(PROBE, &marker).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("in-loop SIGTERM shutdown hung");
        }
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(status.code(), Some(STUCK_DRIVER_EXIT));
    assert_eq!(
        std::fs::read(marker).unwrap(),
        b"native fence and drain after in-loop SIGTERM"
    );
}

#[test]
fn stuck_attached_driver_can_exit_only_after_shutdown_grace() {
    const PROBE: &str = "COGLET_STUCK_SHUTDOWN_MARKER";
    if let Some(marker) = std::env::var_os(PROBE) {
        let (mut app, mut runtime) = UnixStream::pair().unwrap();
        runtime.set_nonblocking(true).unwrap();
        let peer = thread::spawn(move || {
            attach(&mut app);
            drop(app);
        });
        let _ = supervise_shutdown(
            &mut runtime,
            |_| {
                Driver::start(Instant::now() + Duration::from_secs(5), |_, ready| {
                    ready.store(true, Ordering::Release);
                    loop {
                        thread::park();
                    }
                })
            },
            || panic!("unexpected clock"),
            |_, _, _| panic!("unexpected Work query"),
            || {
                std::fs::write(marker, b"entry fenced; original worker grace ran").unwrap();
                Ok(())
            },
        );
        peer.join().unwrap();
        panic!("stuck driver did not force exit");
    }
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("shutdown-before-force-exit");
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "control::driver_shutdown_tests::stuck_attached_driver_can_exit_only_after_shutdown_grace"])
        .env(PROBE, &marker).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("stuck driver shutdown hung");
        }
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(status.code(), Some(STUCK_DRIVER_EXIT));
    assert_eq!(
        std::fs::read(marker).unwrap(),
        b"entry fenced; original worker grace ran"
    );
}
