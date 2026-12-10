use super::*;

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wal_observer_waits_for_a_transient_owner_but_not_a_persistent_one() {
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("state.wal");
    // Hold the real lock until the observer has actually polled and stayed
    // pending. Scheduling cannot release the owner before the observation.
    let owner = coglet_runtime::DurableStore::open(&wal).unwrap();
    assert!(
        coglet_runtime::DurableStore::open(&wal)
            .err()
            .expect("owner really holds the WAL")
            .starts_with("WAL already owned:")
    );
    let waiting = open_wal_when_unowned(&wal, Duration::from_secs(5));
    tokio::pin!(waiting);
    assert!(
        tokio::time::timeout(Duration::from_millis(20), &mut waiting)
            .await
            .is_err(),
        "observer must remain pending while the owner holds the lock"
    );
    drop(owner);
    let store = waiting.await.expect("transient owner releases");
    assert!(store.state().is_none() && store.records().is_empty());
    // A persistent owner (`store`, still held) is never waived: the same
    // helper reports it once its bound passes.
    let refused = open_wal_when_unowned(&wal, Duration::from_millis(100))
        .await
        .err()
        .expect("persistent owner times out");
    assert!(refused.starts_with("WAL still owned after"), "{refused}");
    drop(store);
    drop(
        open_wal_when_unowned(&wal, Duration::from_millis(100))
            .await
            .expect("released owner is observable again"),
    );
    // Non-lock failures are not retried.
    let missing = dir.path().join("absent").join("state.wal");
    let error = open_wal_when_unowned(&missing, Duration::from_secs(5))
        .await
        .err()
        .expect("missing directory is refused");
    assert!(!error.starts_with("WAL"), "{error}");
}
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn push_install_stopped_then_stop_and_repeat_receipt() {
    timed!(async {
        let mut env = Env::new(0x21, Options::default()).await.unwrap();
        // Not yet installed: status is the stopped default with no live commit.
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("stopped".into(), Value::Null)
        );
        let (bundle, receipt) = pushed_and_installed(&mut env).await;
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("stopped".into(), json!(bundle.tip))
        );
        // Identical install (same correlation id) returns the original receipt;
        // a new correlation id for the same installed identity does too.
        let same_id = receipt["correlation_id"].as_str().unwrap().to_owned();
        assert_eq!(env.install_request(same_id, &bundle.initial).await, receipt);
        let original_id = receipt["result"]["operation_id"].clone();
        let again = env
            .install_request(correlation(1001), &bundle.initial)
            .await;
        assert_eq!(again["result"]["operation_id"], original_id, "{again}");
        assert_eq!(again["result"], receipt["result"]);
        // Install did not start it, and stopping a stopped coglet is idempotent.
        assert_eq!(state(&env.simple("hub.status").await).0, "stopped");
        applied(&env.simple("hub.stop").await);
        assert_eq!(state(&env.simple("hub.status").await).0, "stopped");
        // A known-but-unimplemented method is denied (if its request is schema-valid).
        let fetch = env.request("hub.cancel", json!({"id":"cd".repeat(16)}));
        if let Ok(frame) = env.session.request(fetch).await {
            denied(&frame);
        }
    });
}

#[cfg(not(feature = "native-engine"))]
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn start_fails_closed_without_native_engine_and_stays_stopped() {
    timed!(async {
        // No schedule pin, and a schedule pin without the feature: both refuse.
        for (seed, schedule) in [(0x22, false), (0x23, true)] {
            let options = Options {
                native_schedule: schedule,
                ..Options::default()
            };
            let mut env = Env::new(seed, options).await.unwrap();
            let (bundle, _) = pushed_and_installed(&mut env).await;
            let started = env.simple("hub.start").await;
            assert_eq!(error_code(&started), "unavailable", "{started}");
            // No mock fallback: the coglet never became running.
            assert_eq!(
                state(&env.simple("hub.status").await),
                ("stopped".into(), json!(bundle.tip))
            );
        }
    });
}

#[cfg(feature = "native-engine")]
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn install_start_running_stop_with_native_engine() {
    timed!(async {
        let mut env = Env::new(0x24, Options::default()).await.unwrap();
        let (bundle, _) = pushed_and_installed(&mut env).await;
        assert_eq!(state(&env.simple("hub.status").await).0, "stopped");
        let started = env.simple("hub.start").await;
        applied(&started);
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("running".into(), json!(bundle.tip))
        );
        // Repeating start is idempotent.
        applied(&env.simple("hub.start").await);
        assert_eq!(state(&env.simple("hub.status").await).0, "running");
        applied(&env.simple("hub.stop").await);
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("stopped".into(), json!(bundle.tip))
        );
        // Durable stop survives a handler/authority restart.
        env.restart_handler().await;
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("stopped".into(), json!(bundle.tip))
        );
        applied(&env.simple("hub.start").await);
        assert_eq!(state(&env.simple("hub.status").await).0, "running");
        // A running coglet restarts into its durable running state, and stop works.
        env.restart_handler().await;
        assert_eq!(state(&env.simple("hub.status").await).0, "running");
        applied(&env.simple("hub.stop").await);
        assert_eq!(state(&env.simple("hub.status").await).0, "stopped");
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wal_restart_preserves_installed_and_stopped_state() {
    timed!(async {
        let mut env = Env::new(0x25, Options::default()).await.unwrap();
        let (bundle, receipt) = pushed_and_installed(&mut env).await;
        applied(&env.simple("hub.stop").await);
        for _ in 0..2 {
            env.restart_handler().await;
            assert_eq!(
                state(&env.simple("hub.status").await),
                ("stopped".into(), json!(bundle.tip))
            );
        }
        // The durable install receipt is replayed exactly after restart, and
        // the accepted ref still permits only the installed identity.
        assert_eq!(
            env.install_request(correlation(2000), &bundle.initial)
                .await["result"],
            receipt["result"]
        );
        // An install of a different (unaccepted) commit is refused post-restart.
        let other = env.bundle(2, Some(&bundle.tip), &[("note.txt", b"x")]);
        denied(&env.install(&other.initial, &env.delegation()).await);
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("stopped".into(), json!(bundle.tip))
        );
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn install_rejects_wrong_expired_and_wrong_generation_signed_delegations() {
    timed!(async {
        let mut env = Env::new(0x26, Options::default()).await.unwrap();
        let bundle = env.bundle(1, None, &[]);
        assert_eq!(env.push(&bundle).await["result"]["state"], "applied");
        let methods = Options::default().delegation_methods;
        let hub = env.hub.id().to_string();
        let device = env.endpoint.id().to_string();
        let other_node = key(0x66, 9).public().to_string();
        let other_hub = key(0x67, 9).public().to_string();
        let forged = |hub: String,
                      device: String,
                      generation: u64,
                      expires: u64,
                      signer: &SecretKey,
                      coglet: &str| {
            Env::delegation_for(signer, coglet, hub, device, generation, expires, &methods)
        };
        let impostor = key(0x68, 9);
        let cases = [
            (
                "wrong node",
                forged(
                    hub.clone(),
                    other_node,
                    DELEGATION_GEN,
                    DELEGATION_EXPIRES,
                    &env.coglet_key,
                    &env.coglet,
                ),
            ),
            (
                "wrong hub",
                forged(
                    other_hub,
                    device.clone(),
                    DELEGATION_GEN,
                    DELEGATION_EXPIRES,
                    &env.coglet_key,
                    &env.coglet,
                ),
            ),
            (
                "expired",
                forged(
                    hub.clone(),
                    device.clone(),
                    DELEGATION_GEN,
                    T0,
                    &env.coglet_key,
                    &env.coglet,
                ),
            ),
            (
                "generation behind",
                forged(
                    hub.clone(),
                    device.clone(),
                    DELEGATION_GEN - 1,
                    DELEGATION_EXPIRES,
                    &env.coglet_key,
                    &env.coglet,
                ),
            ),
            (
                "generation ahead",
                forged(
                    hub.clone(),
                    device.clone(),
                    DELEGATION_GEN + 1,
                    DELEGATION_EXPIRES,
                    &env.coglet_key,
                    &env.coglet,
                ),
            ),
            (
                "wrong signer",
                forged(
                    hub.clone(),
                    device.clone(),
                    DELEGATION_GEN,
                    DELEGATION_EXPIRES,
                    &impostor,
                    &env.coglet,
                ),
            ),
        ];
        for (name, delegation) in cases {
            // Session prevalidates signed install envelopes. Invoke the actual
            // receiver directly so malformed/expired signatures reach its gate.
            let request = env.request(
                "hub.install",
                json!({"initial":bundle.initial,"delegation":delegation}),
            );
            let reply = coglet_proto::transport::OperationHandler::handle(
                env.handler.as_ref().unwrap(),
                coglet_proto::transport::RequestContext {
                    invocation: std::sync::Arc::new(()),
                    peer: env.hub.id(),
                    local: env.endpoint.id(),
                    deadline: tokio::time::Instant::now() + Duration::from_secs(5),
                },
                request,
            )
            .await;
            let expected = if name == "wrong signer" {
                "invalid_argument"
            } else {
                "permission_denied"
            };
            assert_eq!(error_code(&reply), expected, "{name}: {reply}");
            // Nothing was installed by a rejected delegation.
            assert_eq!(
                state(&env.simple("hub.status").await),
                ("stopped".into(), Value::Null),
                "{name}"
            );
        }
        // Tampering with an otherwise valid signed delegation is also rejected.
        let mut tampered = env.delegation();
        tampered["statement"]["expires"] = json!(DELEGATION_EXPIRES + 1);
        let request = env.request(
            "hub.install",
            json!({"initial":bundle.initial,"delegation":tampered}),
        );
        let rejected = coglet_proto::transport::OperationHandler::handle(
            env.handler.as_ref().unwrap(),
            coglet_proto::transport::RequestContext {
                invocation: std::sync::Arc::new(()),
                peer: env.hub.id(),
                local: env.endpoint.id(),
                deadline: tokio::time::Instant::now() + Duration::from_secs(5),
            },
            request,
        )
        .await;
        assert_eq!(error_code(&rejected), "invalid_argument");
        assert_eq!(state(&env.simple("hub.status").await).1, Value::Null);
        // The exact provisioned delegation still installs.
        let good = env.delegation();
        applied(&env.install(&bundle.initial, &good).await);
        assert_eq!(state(&env.simple("hub.status").await).1, json!(bundle.tip));
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stored_delegation_expiry_and_clock_loss_deny_at_the_exact_second() {
    timed!(async {
        let mut env = Env::new(0x27, Options::default()).await.unwrap();
        let (bundle, receipt) = pushed_and_installed(&mut env).await;
        env.clock.store(DELEGATION_EXPIRES - 1, Ordering::SeqCst);
        assert_eq!(state(&env.simple("hub.status").await).0, "stopped");
        applied(&env.simple("hub.stop").await);
        // now == expires is already expired for every lifecycle method.
        env.clock.store(DELEGATION_EXPIRES, Ordering::SeqCst);
        for method in ["hub.status", "hub.start", "hub.stop"] {
            denied(&env.simple(method).await);
        }
        denied(
            &env.install_request(correlation(3000), &bundle.initial)
                .await,
        );
        env.clock
            .store(DELEGATION_EXPIRES + 10_000, Ordering::SeqCst);
        denied(&env.simple("hub.status").await);
        // Expiry is evaluated from the injected trusted clock, not cached: rewinding
        // it (a test-only fixture clock) restores access, and nothing was mutated.
        env.clock.store(DELEGATION_EXPIRES - 1, Ordering::SeqCst);
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("stopped".into(), json!(bundle.tip))
        );
        assert_eq!(
            env.install_request(correlation(3001), &bundle.initial)
                .await["result"],
            receipt["result"]
        );
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn enrollment_grant_expiry_is_independent_of_delegation_expiry() {
    timed!(async {
        let mut env = Env::new(0x28, Options::default()).await.unwrap();
        let _ = pushed_and_installed(&mut env).await;
        // Grants and scopes expire after the delegation, so only the clock moving
        // past the (later) grant expiry could matter; delegation already denies.
        env.clock.store(T0 + 100_000, Ordering::SeqCst);
        denied(&env.simple("hub.status").await);
        // Pushes use the same enrollment authority and are denied at that time too.
        let bundle = env.bundle(2, None, &[("late.txt", b"x")]);
        let request = env.request(
            "manage.patch",
            json!({"size":bundle.bytes.len(),
                "sha256":hex::encode(Sha256::digest(&bundle.bytes))}),
        );
        if let Ok(frame) = env
            .session
            .patch(request, &mut bundle.bytes.as_slice())
            .await
        {
            denied(&frame);
        }
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_exact_method_and_wrong_generation_pins_are_denied() {
    timed!(async {
        // Delegation only grants install and status: start/stop are outside it even
        // though enrollment grants and scopes exist for them.
        let options = Options {
            delegation_methods: vec!["manage.patch", "hub.install", "hub.status"],
            ..Options::default()
        };
        let mut env = Env::new(0x29, options).await.unwrap();
        let bundle = env.bundle(1, None, &[]);
        assert_eq!(env.push(&bundle).await["result"]["state"], "applied");
        let provisioned = Env::delegation_for(
            &env.coglet_key,
            &env.coglet,
            env.hub.id().to_string(),
            env.endpoint.id().to_string(),
            DELEGATION_GEN,
            DELEGATION_EXPIRES,
            &["manage.patch", "hub.install", "hub.status"],
        );
        applied(&env.install(&bundle.initial, &provisioned).await);
        denied(&env.simple("hub.start").await);
        denied(&env.simple("hub.stop").await);
        assert_eq!(state(&env.simple("hub.status").await).0, "stopped");
    });

    for (seed, options, name) in [
        (
            0x2a,
            Options {
                pin_delegation_generation: DELEGATION_GEN + 1,
                ..Options::default()
            },
            "delegation pin",
        ),
        (
            0x2b,
            Options {
                pin_grant_generation: GRANT_GEN + 1,
                ..Options::default()
            },
            "grant pin",
        ),
    ] {
        timed!(async {
            let mut env = Env::new(seed, options).await.unwrap();
            let bundle = env.bundle(1, None, &[]);
            // Push uses the grant pin: a wrong grant generation cannot even push.
            let request = env.request(
                "manage.patch",
                json!({"size":bundle.bytes.len(),
                    "sha256":hex::encode(Sha256::digest(&bundle.bytes))}),
            );
            let pushed = env
                .session
                .patch(request, &mut bundle.bytes.as_slice())
                .await;
            // Current patches require BOTH generation pins before credit. A
            // transport error is not a successful authority-negative assertion.
            let rejected = pushed.expect("typed pre-credit authority denial");
            assert_eq!(error_code(&rejected), "permission_denied", "{name}");
            let delegation = env.delegation();
            denied(&env.install(&bundle.initial, &delegation).await);
            denied(&env.simple("hub.status").await);
            denied(&env.simple("hub.start").await);
        });
    }
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unauthorized_peer_context_ticket_and_target_are_denied() {
    timed!(async {
        let mut env = Env::new(0x2c, Options::default()).await.unwrap();
        let (bundle, _) = pushed_and_installed(&mut env).await;
        let wrong_actor = format!("hub:{}", key(0x6a, 1).public());
        let other_ticket = "cd".repeat(16);
        let contexts = [
            ("wrong actor", wrong_actor.clone(), Some(env.ticket.clone())),
            ("wrong ticket", env.actor.clone(), Some(other_ticket)),
            ("missing ticket", env.actor.clone(), None),
        ];
        for (name, actor, ticket) in contexts {
            for method in ["hub.status", "hub.start", "hub.stop"] {
                let request =
                    env.request_with(method, correlation(4000), json!({}), &actor, ticket.clone());
                denied(&env.call(request).await);
                let _ = name;
            }
            let request = env.request_with(
                "hub.install",
                correlation(4001),
                json!({"initial":bundle.initial,"delegation":env.delegation()}),
                &actor,
                ticket.clone(),
            );
            let reply = env.call(request).await;
            assert_eq!(error_code(&reply), "permission_denied", "{name}");
        }
        // Unpinned target.
        let mut request = env.request("hub.status", json!({}));
        request["target"] = json!(format!("coglet:{}", key(0x6b, 3).public()));
        denied(&env.call(request).await);
        // The authorised context still works, so every denial was specific.
        assert_eq!(state(&env.simple("hub.status").await).0, "stopped");

        // A different router identity is not the pinned hub, even with a valid
        // iroh session and the correct-looking context.
        let rogue = MockHub::with_clock(key(0x6c, 1), Arc::new(|| Some(T0)))
            .await
            .unwrap();
        let (_device_session, rogue_session, job) =
            attach(&rogue, &env.endpoint, env.handler.as_ref().unwrap(), None)
                .await
                .unwrap();
        let reply = rogue_session
            .request(env.request_with(
                "hub.status",
                correlation(4002),
                json!({}),
                &env.actor,
                Some(env.ticket.clone()),
            ))
            .await
            .unwrap();
        denied(&reply);
        let reply = rogue_session
            .request(env.request_with(
                "hub.stop",
                correlation(4003),
                json!({}),
                &env.actor,
                Some(env.ticket.clone()),
            ))
            .await
            .unwrap();
        denied(&reply);
        let rogue_bundle = env.bundle(2, Some(&bundle.tip), &[("rogue.txt", b"x")]);
        let push = env.request(
            "manage.patch",
            json!({"size":rogue_bundle.bytes.len(),
                "sha256":hex::encode(Sha256::digest(&rogue_bundle.bytes))}),
        );
        if let Ok(frame) = rogue_session
            .patch(push, &mut rogue_bundle.bytes.as_slice())
            .await
        {
            denied(&frame);
        }
        job.abort();
        rogue.shutdown().await;
        // Nothing changed for the real router.
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("stopped".into(), json!(bundle.tip))
        );
    });
}
