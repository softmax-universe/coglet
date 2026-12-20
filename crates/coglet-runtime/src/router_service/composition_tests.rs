use super::*;
#[test]
fn installed_work_rejects_unjoined_producer_output_lease() {
    for profile in [json!({}), json!([]), json!("profile")] {
        assert!(!work_profile_shape(
            &json!({"work_executor":{},"profile":profile})
        ));
    }
    assert!(work_profile_shape(&json!({"profile":{}})));
    assert!(work_profile_shape(&json!({"work_executor":{}})));
}

#[test]
fn reconnect_rejects_home_peering_and_invalid_backoff() {
    let base = json!({
        "hub": iroh::SecretKey::generate().public().to_string(),
        "device": iroh::SecretKey::generate().public().to_string(),
        "identity_stdin": true,
        "authority_path": "/tmp/a.sqlite",
        "validator_path": "/tmp/v",
        "wal_root": "/tmp/wal",
        "quarantine": "/tmp/q",
        "catalog": [],
        "grants": {},
        "hub_addr": "127.0.0.1:56873",
        "targets": {},
        "reconnect": {"initial_backoff_ms": 500, "max_backoff_ms": 100}
    });
    let err = run_with_composition_bytes(&serde_json::to_vec(&base).unwrap(), None).unwrap_err();
    assert!(err.contains("backoff"));
}

#[test]
fn next_reconnect_delay_doubles_caps_and_stops_at_max_attempts() {
    let cfg = ReconnectConfig {
        initial_backoff_ms: 100,
        max_backoff_ms: 250,
        max_attempts: Some(4),
    };
    let mut attempts = 0;
    let mut backoff = cfg.initial_backoff_ms;
    assert_eq!(
        next_reconnect_delay(&cfg, &mut attempts, &mut backoff),
        Some(Duration::from_millis(100))
    );
    assert_eq!(
        next_reconnect_delay(&cfg, &mut attempts, &mut backoff),
        Some(Duration::from_millis(200))
    );
    assert_eq!(
        next_reconnect_delay(&cfg, &mut attempts, &mut backoff),
        Some(Duration::from_millis(250))
    );
    assert_eq!(
        next_reconnect_delay(&cfg, &mut attempts, &mut backoff),
        None
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reconnect_retries_transient_enroll_and_disconnect_then_stops_on_refusal() {
    use coglet_proto::transport::{OperationHandler, RequestContext};
    use std::{
        pin::Pin,
        sync::atomic::{AtomicUsize, Ordering},
    };
    use tokio::sync::Notify;

    struct MockHub {
        seen_invites: Arc<std::sync::Mutex<Vec<Option<String>>>>,
        attempt: Arc<AtomicUsize>,
    }
    impl OperationHandler for MockHub {
        fn handle<'a>(
            &'a self,
            _context: RequestContext,
            request: Value,
        ) -> Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
            Box::pin(async move {
                let method = request["method"].as_str().unwrap_or_default();
                let id = request["correlation_id"].clone();
                if method == "hub.enroll" {
                    let invite = request["params"]["invite"].as_str().map(str::to_owned);
                    self.seen_invites.lock().unwrap().push(invite);
                    let _ = self.attempt.fetch_add(1, Ordering::SeqCst);
                    return json!({
                        "type": "error",
                        "correlation_id": id,
                        "error": {"code": "permission_denied", "message": "revoked", "retryable": false}
                    });
                }
                json!({
                    "type": "error",
                    "correlation_id": id,
                    "error": {"code": "permission_denied", "message": "unsupported", "retryable": false}
                })
            })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let hub_ep = Endpoint::builder(presets::Minimal)
        .alpns(vec![ALPN.to_vec()])
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
        .unwrap()
        .bind()
        .await
        .unwrap();
    let hub_id = hub_ep.id();
    let dev_key = SecretKey::generate();
    let key_path = dir.path().join("id.key");
    std::fs::write(&key_path, dev_key.to_bytes()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let authority_path = dir.path().join("authority.sqlite");
    let _ = Authority::open(&authority_path).unwrap();
    let wal_root = dir.path().join("wal");
    let quarantine = dir.path().join("quarantine");
    std::fs::create_dir_all(&wal_root).unwrap();
    std::fs::create_dir_all(&quarantine).unwrap();

    let invite = "ab".repeat(32);
    let seen_invites = Arc::new(std::sync::Mutex::new(Vec::new()));
    let attempt = Arc::new(AtomicUsize::new(0));
    let got_enroll_0 = Arc::new(Notify::new());
    let got_enroll_1 = Arc::new(Notify::new());
    let hub_task = tokio::spawn({
        let hub_ep = hub_ep.clone();
        let invite = invite.clone();
        let seen_invites = seen_invites.clone();
        let attempt = attempt.clone();
        let got_enroll_0 = got_enroll_0.clone();
        let got_enroll_1 = got_enroll_1.clone();
        async move {
            // Attempt 0: close after receiving hub.enroll before replying -> ambiguous transport loss
            let conn0 = hub_ep.accept().await.unwrap().await.unwrap();
            let sess0 = Session::new(conn0.clone(), hub_id, Role::Hub).unwrap();
            struct DropEarly {
                seen: Arc<std::sync::Mutex<Vec<Option<String>>>>,
                notify: Arc<Notify>,
            }
            impl OperationHandler for DropEarly {
                fn handle<'a>(
                    &'a self,
                    _context: RequestContext,
                    request: Value,
                ) -> Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
                    Box::pin(async move {
                        self.seen
                            .lock()
                            .unwrap()
                            .push(request["params"]["invite"].as_str().map(str::to_owned));
                        self.notify.notify_one();
                        tokio::time::sleep(Duration::from_secs(30)).await;
                        json!({})
                    })
                }
            }
            let t0 = tokio::spawn(sess0.serve(Arc::new(DropEarly {
                seen: seen_invites.clone(),
                notify: got_enroll_0.clone(),
            })));
            got_enroll_0.notified().await;
            conn0.close(1u32.into(), b"transient drop");
            t0.abort();
            attempt.store(1, Ordering::SeqCst);

            // Attempt 1: device probes invite=null first (refused because Attempt 0 didn't commit),
            // then immediately presents the unconsumed invite and enters serve.
            let conn1 = hub_ep.accept().await.unwrap().await.unwrap();
            let sess1 = Session::new(conn1.clone(), hub_id, Role::Hub).unwrap();
            struct EnrollOk {
                hub: String,
                expected_invite: String,
                seen: Arc<std::sync::Mutex<Vec<Option<String>>>>,
                notify: Arc<Notify>,
            }
            impl OperationHandler for EnrollOk {
                fn handle<'a>(
                    &'a self,
                    context: RequestContext,
                    request: Value,
                ) -> Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
                    Box::pin(async move {
                        let inv = request["params"]["invite"].as_str().map(str::to_owned);
                        self.seen.lock().unwrap().push(inv.clone());
                        if inv.as_deref() != Some(self.expected_invite.as_str()) {
                            return json!({
                                "type": "error",
                                "correlation_id": request["correlation_id"],
                                "error": {"code": "permission_denied", "message": "not enrolled", "retryable": false}
                            });
                        }
                        self.notify.notify_one();
                        json!({
                            "type": "reply",
                            "correlation_id": request["correlation_id"],
                            "result": {
                                "selection": {"version": "2.0"},
                                "device": context.peer.to_string(),
                                "hub": self.hub
                            }
                        })
                    })
                }
            }
            let t1 = tokio::spawn(sess1.clone().serve(Arc::new(EnrollOk {
                hub: hub_id.to_string(),
                expected_invite: invite.clone(),
                seen: seen_invites.clone(),
                notify: got_enroll_1.clone(),
            })));
            got_enroll_1.notified().await;
            let ping = sess1
                .request(json!({
                    "method": "device.command",
                    "target": null,
                    "correlation_id": "cc".repeat(16),
                    "timeout_ms": 2000,
                    "params": {"command": "status", "args": {}}
                }))
                .await
                .expect("device entered serve");
            assert_eq!(ping["type"], "error");
            conn1.close(1u32.into(), b"disconnect after enroll");
            let _ = t1.await;

            // Attempt 2: explicit enrollment refusal -> fail closed immediately (pending_invite was cleared to None)
            let conn2 = hub_ep.accept().await.unwrap().await.unwrap();
            let sess2 = Session::new(conn2, hub_id, Role::Hub).unwrap();
            let _ = sess2
                .serve(Arc::new(MockHub {
                    seen_invites,
                    attempt,
                }))
                .await;
        }
    });

    let cfg = json!({
        "hub": hub_id.to_string(),
        "device": dev_key.public().to_string(),
        "identity_path": key_path,
        "authority_path": authority_path,
        "validator_path": dir.path().join("unused-validator"),
        "wal_root": wal_root,
        "quarantine": quarantine,
        "catalog": [],
        "grants": {},
        "invite": invite,
        "hub_addr": hub_ep.bound_sockets()[0].to_string(),
        "targets": {},
        "reconnect": {"initial_backoff_ms": 20, "max_backoff_ms": 40, "max_attempts": 5}
    });
    let err = tokio::time::timeout(
        Duration::from_secs(15),
        run_async_bytes(&serde_json::to_vec(&cfg).unwrap(), None, None),
    )
    .await
    .expect("reconnect test timed out")
    .unwrap_err();
    assert!(err.contains("enrollment refused"), "unexpected err: {err}");
    let invites = seen_invites.lock().unwrap().clone();
    assert_eq!(invites.len(), 4, "invites seen: {invites:?}");
    assert_eq!(invites[0].as_deref(), Some(invite.as_str()));
    assert_eq!(invites[1], None);
    assert_eq!(invites[2].as_deref(), Some(invite.as_str()));
    assert_eq!(invites[3], None);
    hub_task.abort();
    hub_ep.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reconnect_stops_when_max_attempts_reached() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let dev_key = SecretKey::generate();
    let key_path = dir.path().join("id.key");
    std::fs::write(&key_path, dev_key.to_bytes()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let authority_path = dir.path().join("authority.sqlite");
    let _ = Authority::open(&authority_path).unwrap();
    let wal_root = dir.path().join("wal");
    let quarantine = dir.path().join("quarantine");
    std::fs::create_dir_all(&wal_root).unwrap();
    std::fs::create_dir_all(&quarantine).unwrap();

    let drop_ep = Endpoint::builder(presets::Minimal)
        .alpns(vec![ALPN.to_vec()])
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
        .unwrap()
        .bind()
        .await
        .unwrap();
    let addr = drop_ep.bound_sockets()[0].to_string();
    let hub_id = drop_ep.id().to_string();
    let seen = Arc::new(AtomicUsize::new(0));
    let drop_task = tokio::spawn({
        let drop_ep = drop_ep.clone();
        let seen = seen.clone();
        async move {
            while let Some(inc) = drop_ep.accept().await {
                seen.fetch_add(1, Ordering::SeqCst);
                if let Ok(conn) = inc.await {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    conn.close(1u32.into(), b"drop");
                }
            }
        }
    });

    let cfg = json!({
        "hub": hub_id,
        "device": dev_key.public().to_string(),
        "identity_path": key_path,
        "authority_path": authority_path,
        "validator_path": dir.path().join("unused-validator"),
        "wal_root": wal_root,
        "quarantine": quarantine,
        "catalog": [],
        "grants": {},
        "hub_addr": addr,
        "targets": {},
        "reconnect": {"initial_backoff_ms": 10, "max_backoff_ms": 20, "max_attempts": 2}
    });
    let err = tokio::time::timeout(
        Duration::from_secs(10),
        run_async_bytes(&serde_json::to_vec(&cfg).unwrap(), None, None),
    )
    .await
    .expect("max_attempts test timed out")
    .unwrap_err();
    assert!(!err.is_empty());
    assert_eq!(seen.load(Ordering::SeqCst), 2);
    drop_task.abort();
    drop_ep.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reconnect_retries_retryable_error_and_recovers_lost_committed_invite() {
    use coglet_proto::transport::{OperationHandler, RequestContext};
    use std::{
        pin::Pin,
        sync::atomic::{AtomicBool, Ordering},
    };
    use tokio::sync::Notify;

    let dir = tempfile::tempdir().unwrap();
    let hub_ep = Endpoint::builder(presets::Minimal)
        .alpns(vec![ALPN.to_vec()])
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
        .unwrap()
        .bind()
        .await
        .unwrap();
    let hub_id = hub_ep.id();
    let dev_key = SecretKey::generate();
    let key_path = dir.path().join("id.key");
    std::fs::write(&key_path, dev_key.to_bytes()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let authority_path = dir.path().join("authority.sqlite");
    let _ = Authority::open(&authority_path).unwrap();
    let wal_root = dir.path().join("wal");
    let quarantine = dir.path().join("quarantine");
    std::fs::create_dir_all(&wal_root).unwrap();
    std::fs::create_dir_all(&quarantine).unwrap();

    let invite = "cd".repeat(32);
    let seen = Arc::new(std::sync::Mutex::new(Vec::<Option<String>>::new()));
    let committed = Arc::new(AtomicBool::new(false));
    let got_committed_req = Arc::new(Notify::new());
    let hub_task = tokio::spawn({
        let hub_ep = hub_ep.clone();
        let invite = invite.clone();
        let seen = seen.clone();
        let committed = committed.clone();
        let got_committed_req = got_committed_req.clone();
        async move {
            // Attempt 0: retryable=true enrollment error triggers backoff retry.
            struct RetryableErr(Arc<std::sync::Mutex<Vec<Option<String>>>>);
            impl OperationHandler for RetryableErr {
                fn handle<'a>(
                    &'a self,
                    _context: RequestContext,
                    request: Value,
                ) -> Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
                    Box::pin(async move {
                        self.0
                            .lock()
                            .unwrap()
                            .push(request["params"]["invite"].as_str().map(str::to_owned));
                        json!({
                            "type": "error",
                            "correlation_id": request["correlation_id"],
                            "error": {"code": "unavailable", "message": "busy", "retryable": true}
                        })
                    })
                }
            }
            let conn0 = hub_ep.accept().await.unwrap().await.unwrap();
            let sess0 = Session::new(conn0, hub_id, Role::Hub).unwrap();
            let _ = sess0.serve(Arc::new(RetryableErr(seen.clone()))).await;

            // Attempt 1: hub commits invite (marks committed=true) then closes connection BEFORE sending reply.
            struct CommitThenDrop {
                expected_invite: String,
                seen: Arc<std::sync::Mutex<Vec<Option<String>>>>,
                committed: Arc<AtomicBool>,
                notify: Arc<Notify>,
            }
            impl OperationHandler for CommitThenDrop {
                fn handle<'a>(
                    &'a self,
                    _context: RequestContext,
                    request: Value,
                ) -> Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
                    Box::pin(async move {
                        let inv = request["params"]["invite"].as_str().map(str::to_owned);
                        self.seen.lock().unwrap().push(inv.clone());
                        assert_eq!(inv.as_deref(), Some(self.expected_invite.as_str()));
                        self.committed.store(true, Ordering::SeqCst);
                        self.notify.notify_one();
                        tokio::time::sleep(Duration::from_secs(30)).await;
                        json!({})
                    })
                }
            }
            let conn1 = hub_ep.accept().await.unwrap().await.unwrap();
            let sess1 = Session::new(conn1.clone(), hub_id, Role::Hub).unwrap();
            let t1 = tokio::spawn(sess1.serve(Arc::new(CommitThenDrop {
                expected_invite: invite.clone(),
                seen: seen.clone(),
                committed: committed.clone(),
                notify: got_committed_req.clone(),
            })));
            got_committed_req.notified().await;
            conn1.close(1u32.into(), b"lost committed reply");
            t1.abort();

            // Attempt 2: must recover with invite=null first (refuses consumed invite!).
            struct RecoverNullInvite {
                hub: String,
                seen: Arc<std::sync::Mutex<Vec<Option<String>>>>,
                committed: Arc<AtomicBool>,
                notify: Arc<Notify>,
            }
            impl OperationHandler for RecoverNullInvite {
                fn handle<'a>(
                    &'a self,
                    context: RequestContext,
                    request: Value,
                ) -> Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
                    Box::pin(async move {
                        let inv = request["params"]["invite"].as_str().map(str::to_owned);
                        self.seen.lock().unwrap().push(inv.clone());
                        if inv.is_none() && self.committed.load(Ordering::SeqCst) {
                            self.notify.notify_one();
                            return json!({
                                "type": "reply",
                                "correlation_id": request["correlation_id"],
                                "result": {
                                    "selection": {"version": "2.0"},
                                    "device": context.peer.to_string(),
                                    "hub": self.hub
                                }
                            });
                        }
                        json!({
                            "type": "error",
                            "correlation_id": request["correlation_id"],
                            "error": {"code": "permission_denied", "message": "consumed", "retryable": false}
                        })
                    })
                }
            }
            let got_recover = Arc::new(Notify::new());
            let conn2 = hub_ep.accept().await.unwrap().await.unwrap();
            let sess2 = Session::new(conn2.clone(), hub_id, Role::Hub).unwrap();
            let t2 = tokio::spawn(sess2.clone().serve(Arc::new(RecoverNullInvite {
                hub: hub_id.to_string(),
                seen: seen.clone(),
                committed,
                notify: got_recover.clone(),
            })));
            got_recover.notified().await;
            let ping = sess2
                .request(json!({
                    "method": "device.command",
                    "target": null,
                    "correlation_id": "dd".repeat(16),
                    "timeout_ms": 2000,
                    "params": {"command": "status", "args": {}}
                }))
                .await
                .expect("recovered into serve");
            assert_eq!(ping["type"], "error");
            conn2.close(1u32.into(), b"end session");
            let _ = t2.await;

            // Attempt 3: terminal non-retryable refusal stops cleanly.
            let conn3 = hub_ep.accept().await.unwrap().await.unwrap();
            let sess3 = Session::new(conn3, hub_id, Role::Hub).unwrap();
            struct TerminalRefuse(Arc<std::sync::Mutex<Vec<Option<String>>>>);
            impl OperationHandler for TerminalRefuse {
                fn handle<'a>(
                    &'a self,
                    _context: RequestContext,
                    request: Value,
                ) -> Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
                    Box::pin(async move {
                        self.0
                            .lock()
                            .unwrap()
                            .push(request["params"]["invite"].as_str().map(str::to_owned));
                        json!({
                            "type": "error",
                            "correlation_id": request["correlation_id"],
                            "error": {"code": "permission_denied", "message": "revoked", "retryable": false}
                        })
                    })
                }
            }
            let _ = sess3.serve(Arc::new(TerminalRefuse(seen))).await;
        }
    });

    let cfg = json!({
        "hub": hub_id.to_string(),
        "device": dev_key.public().to_string(),
        "identity_path": key_path,
        "authority_path": authority_path,
        "validator_path": dir.path().join("unused-validator"),
        "wal_root": wal_root,
        "quarantine": quarantine,
        "catalog": [],
        "grants": {},
        "invite": invite,
        "hub_addr": hub_ep.bound_sockets()[0].to_string(),
        "targets": {},
        "reconnect": {"initial_backoff_ms": 10, "max_backoff_ms": 20, "max_attempts": 6}
    });
    let err = tokio::time::timeout(
        Duration::from_secs(15),
        run_async_bytes(&serde_json::to_vec(&cfg).unwrap(), None, None),
    )
    .await
    .expect("retryable/commit recovery timed out")
    .unwrap_err();
    assert!(err.contains("enrollment refused"), "unexpected err: {err}");
    let recorded = seen.lock().unwrap().clone();
    assert_eq!(recorded.len(), 4, "recorded invites: {recorded:?}");
    assert_eq!(recorded[0].as_deref(), Some(invite.as_str()));
    assert_eq!(recorded[1].as_deref(), Some(invite.as_str()));
    assert_eq!(recorded[2], None);
    assert_eq!(recorded[3], None);
    hub_task.abort();
    hub_ep.close().await;
}
