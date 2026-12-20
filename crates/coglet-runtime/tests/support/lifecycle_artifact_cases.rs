use super::*;

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn install_without_accepted_push_is_refused() {
    timed!(async {
        let mut env = Env::new(0x2d, Options::default()).await.unwrap();
        // Perfectly signed ref and delegation, but no push was ever accepted.
        let never_pushed = env.bundle(1, None, &[]);
        let delegation = env.delegation();
        denied(&env.install(&never_pushed.initial, &delegation).await);
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("stopped".into(), Value::Null)
        );
        denied(&env.simple("hub.start").await);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn start_and_restart_revalidate_installed_artifact_not_newer_staged_ref() {
    timed!(async {
        let mut env = Env::new(0x2e, Options::default()).await.unwrap();
        let (bundle, _) = pushed_and_installed(&mut env).await;
        // Control: the installed commit is readable through status.
        assert_eq!(state(&env.simple("hub.status").await).1, json!(bundle.tip));
        if NATIVE {
            applied(&env.simple("hub.start").await);
            assert_eq!(state(&env.simple("hub.status").await).0, "running");
        }
        // An invalid replacement fails without changing the live installed code.
        let next = env.bundle_wasm(2, Some(&bundle.tip), &[("next.txt", b"n")], "(module)");
        use patch_receipt_custody as custody;
        let request = custody::request(&mut env, &next);
        let rejected = custody::send(&env, &request, &next).await;
        assert_eq!(rejected["result"]["state"], "failed");
        assert_eq!(rejected["result"]["error"]["code"], "invalid_argument");
        let original = custody::original(&env, &request, &next);
        let audit = custody::audit(&env, &request, &next, &rejected["result"]);
        let started = env.simple("hub.start").await;
        if NATIVE {
            applied(&started);
            env.restart_handler().await;
        } else {
            assert_eq!(error_code(&started), "unavailable");
        }
        assert_eq!(
            state(&env.simple("hub.status").await),
            (
                if NATIVE { "running" } else { "stopped" }.into(),
                json!(bundle.tip)
            )
        );
        // A failed installed delta never becomes initial-install staging. Its
        // bare revision selector lacks an applied root proof; do not mistake it
        // for the historical accepted-ref conflict path.
        let refused_install = env.install_request(correlation(5000), &next.initial).await;
        assert_eq!(
            error_code(&refused_install),
            "permission_denied",
            "{refused_install}"
        );
        assert_eq!(
            env.simple("hub.status").await["result"]["live_tree"],
            bundle.tip
        );
        assert_eq!(env.simple("hub.status").await["result"]["generation"], 1);
        // Stop is a safety operation: a refused replacement must not prevent it.
        applied(&env.simple("hub.stop").await);
        let shared = env
            .handler
            .as_ref()
            .unwrap()
            .share_service(&env.coglet)
            .unwrap();
        assert_eq!(shared.lock().unwrap().managed_status()["state"], "stopped");
        // This must also work with no in-memory service after reopening the WAL.
        drop(shared);
        env.restart_handler().await;
        applied(&env.simple("hub.stop").await);
        assert_eq!(custody::original(&env, &request, &next), original);
        assert_eq!(
            custody::audit(&env, &request, &next, &rejected["result"]),
            audit
        );
        let wal = env.retire_handler().await;
        let (saved, cuts) = custody::cuts(&wal);
        assert!(
            cuts.is_empty(),
            "invalid executable cannot create a successor"
        );
        assert_eq!(saved["managed"]["live_commit"], bundle.tip);
        assert_eq!(
            saved["managed"]["identity"]["patch"],
            coglet_proto::manage_patch::Patch::decode(&bundle.bytes)
                .unwrap()
                .value()
                .clone()
        );
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn start_refuses_tampered_retained_bundle_bytes() {
    timed!(async {
        let mut env = Env::new(0x2f, Options::default()).await.unwrap();
        pushed_and_installed(&mut env).await;
        // Authenticate the unmodified original root first. The default build
        // separately refuses native execution; native mode must actually start.
        let control = env.simple("hub.start").await;
        if NATIVE {
            applied(&control);
        } else {
            assert_eq!(error_code(&control), "unavailable");
        }
        applied(&env.simple("hub.stop").await);
        let wal = env.retire_handler().await;
        let mut store = coglet_runtime::DurableStore::open(&wal).unwrap();
        let mut state = store.state().unwrap().clone();
        let signature = state
            .pointer_mut("/managed/identity/patch/signature")
            .expect("actual retained signed root in original WAL");
        assert_ne!(*signature, json!("00".repeat(64)));
        *signature = json!("00".repeat(64));
        // Model a local disk attacker with a fresh checksum, not an accidental
        // torn-write failure or a no-op on the retired Git audit table.
        store.commit(&state, None).unwrap();
        drop(store);
        let before = std::fs::read(&wal).unwrap();
        env.reopen_handler(false).await;
        for _ in 0..2 {
            assert_eq!(env.simple("hub.start").await["type"], "error");
            assert!(
                env.handler
                    .as_ref()
                    .unwrap()
                    .share_service(&env.coglet)
                    .is_none()
            );
        }
        env.retire_handler().await;
        assert_eq!(
            std::fs::read(&wal).unwrap(),
            before,
            "no repair/reinitialization or guest entry"
        );
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn start_refuses_after_authority_loses_the_installed_artifact() {
    timed!(async {
        let mut env = Env::new(0x30, Options::default()).await.unwrap();
        pushed_and_installed(&mut env).await;
        applied(&env.simple("hub.stop").await);
        let wal = env.retire_handler().await;
        let mut store = coglet_runtime::DurableStore::open(&wal).unwrap();
        let mut state = store.state().unwrap().clone();
        // Root authority now lives in the original WAL, not a duplicate SQL
        // accepted-ref ledger. Loss of that actual signed artifact fails closed.
        assert!(
            state
                .pointer_mut("/managed/identity")
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove("patch")
                .is_some()
        );
        store.commit(&state, None).unwrap();
        drop(store);
        let before = std::fs::read(&wal).unwrap();
        env.reopen_handler(false).await;
        assert_eq!(env.simple("hub.start").await["type"], "error");
        assert!(
            env.handler
                .as_ref()
                .unwrap()
                .share_service(&env.coglet)
                .is_none()
        );
        env.retire_handler().await;
        assert_eq!(std::fs::read(&wal).unwrap(), before);
    });
}

/// Take the real service mutex exactly when the request samples the clock for
/// its in-callback gate (after runtime_boundary's two samples, i.e. after the
/// full initial authority check and while the SQL guard is held). The handler
/// then blocks on the service mutex; advance the trusted clock to `expiry` and
/// release. Returns the reply.
async fn expire_while_service_locked(env: &mut Env, request: Value, expiry: u64) -> Value {
    let shared = env
        .handler
        .as_ref()
        .unwrap()
        .share_service(&env.coglet)
        .expect("installed service");
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let holder = Arc::new(Mutex::new(None));
    let holder_slot = holder.clone();
    let target = env.reads.load(Ordering::SeqCst) + 3;
    *env.trap.lock().unwrap() = Some((
        target,
        Box::new(move || {
            let (locked_tx, locked_rx) = std::sync::mpsc::channel();
            *holder_slot.lock().unwrap() = Some(std::thread::spawn(move || {
                let guard = shared.lock().unwrap();
                locked_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                drop(guard);
            }));
            locked_rx.recv().unwrap();
        }),
    ));
    let session = env.session.clone();
    let call = tokio::spawn(async move { session.request(request).await });
    for _ in 0..4000 {
        if holder.lock().unwrap().is_some() && env.reads.load(Ordering::SeqCst) >= target {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        holder.lock().unwrap().is_some() && env.reads.load(Ordering::SeqCst) >= target,
        "request never reached the in-callback gate"
    );
    // Give the authorized request time to reach its service-mutex wait; the
    // outcome does not depend on this (any later acquire is rechecked).
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!call.is_finished(), "request must be blocked on the mutex");
    env.clock.store(expiry, Ordering::SeqCst);
    release_tx.send(()).unwrap();
    holder.lock().unwrap().take().unwrap().join().unwrap();
    let reply = call.await.unwrap().expect("terminal frame");
    env.clock.store(T0, Ordering::SeqCst);
    reply
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn delegation_expiring_while_waiting_for_service_mutex_denies_every_method() {
    timed!(async {
        let mut env = Env::new(0x32, Options::default()).await.unwrap();
        let (bundle, _) = pushed_and_installed(&mut env).await;
        for method in ["hub.start", "hub.status", "hub.install", "hub.stop"] {
            // A running coglet makes a wrongly applied stop observable.
            if NATIVE && method == "hub.stop" {
                applied(&env.simple("hub.start").await);
            }
            let shared = env
                .handler
                .as_ref()
                .unwrap()
                .share_service(&env.coglet)
                .unwrap();
            let before = shared.lock().unwrap().managed_status();
            let request = if method == "hub.install" {
                let delegation = env.delegation();
                env.request(
                    method,
                    json!({"initial":bundle.initial,"delegation":delegation}),
                )
            } else {
                env.request(method, json!({}))
            };
            // Exactly the delegation expiry: grants/scopes are still valid, so
            // only the signed delegation window can deny.
            let reply = expire_while_service_locked(&mut env, request, DELEGATION_EXPIRES).await;
            denied(&reply);
            assert_eq!(shared.lock().unwrap().managed_status(), before, "{method}");
        }
        assert_eq!(
            state(&env.simple("hub.status").await),
            (
                if NATIVE { "running" } else { "stopped" }.into(),
                json!(bundle.tip)
            )
        );
        applied(&env.simple("hub.stop").await);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn start_requires_present_well_formed_clear_kill_switch() {
    timed!(async {
        let mut env = Env::new(0x31, Options::default()).await.unwrap();
        let (bundle, _) = pushed_and_installed(&mut env).await;
        let kill = env.root.join("kill.json");
        for (contents, expected) in [
            (Some("{\"latched\":true}"), "permission_denied"),
            (None, "unavailable"),
            (Some("not json"), "unavailable"),
            (Some("{}"), "unavailable"),
            (Some("{\"latched\":\"false\"}"), "unavailable"),
            (Some("{\"latched\":false,\"extra\":true}"), "unavailable"),
        ] {
            if let Some(contents) = contents {
                std::fs::write(&kill, contents).unwrap();
            } else {
                std::fs::remove_file(&kill).unwrap();
            }
            let reply = env.simple("hub.start").await;
            assert_eq!(error_code(&reply), expected, "{contents:?}: {reply}");
            assert_eq!(
                state(&env.simple("hub.status").await),
                ("stopped".into(), json!(bundle.tip))
            );
            applied(&env.simple("hub.stop").await);
        }
        // An absent configuration path also fails closed, independently of file IO.
        env.config.kill_switch = None;
        env.restart_handler().await;
        assert_eq!(error_code(&env.simple("hub.start").await), "unavailable");
        env.config.kill_switch = Some(kill.clone());
        std::fs::write(kill, b"{\"latched\":false}").unwrap();
        env.restart_handler().await;
        let start = env.simple("hub.start").await;
        if NATIVE {
            applied(&start);
        } else {
            assert_eq!(error_code(&start), "unavailable");
        }
        applied(&env.simple("hub.stop").await);
    });
}

/// Explicit local scheduler invocation, NOT an adapter-socket execution claim.
/// The service and code come from the authenticated handler's real installation.
#[cfg(feature = "native-engine")]
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn handler_installed_native_guest_commits_a_real_step_and_journal() {
    timed!(async {
        let mut env = Env::new(0x36, Options::default()).await.unwrap();
        let (bundle, _) = pushed_and_installed(&mut env).await;
        applied(&env.simple("hub.start").await);
        let shared = env
            .handler
            .as_ref()
            .unwrap()
            .share_service(&env.coglet)
            .unwrap();
        let journal = {
            let mut service = shared.lock().unwrap();
            let setup = service.managed_setup().clone();
            let code = hex::decode(
                setup["initial_files"]["/code/bin/step.wasm"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(code, wat::parse_str(WASM_WAT).unwrap());
            let cases: Value =
                serde_json::from_str(include_str!("../../../../conformance/abi/cases.json"))
                    .unwrap();
            let mut inputs = cases
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["name"] == "no-effects")
                .unwrap()["steps"][0]["send"]["inputs"]
                .clone();
            inputs["budgets"] = setup["manifest"]["budgets"].clone();
            inputs["grants"] = env.config.grants["operations"].clone();
            let event = inputs["events"][0].clone();
            coglet_runtime::validate("event", &event).unwrap();
            service.enqueue(event).unwrap();
            assert!(service.records().is_empty());
            let mut engine =
                coglet_runtime::NativeEngine::new(code, &inputs["budgets"], 8_388_608, 65_536)
                    .unwrap();
            let result = service
                .run_next(&inputs, &mut engine)
                .unwrap()
                .expect("queued event executes");
            assert_eq!(result["journal"]["status"], "committed", "{result}");
            assert_eq!(result["journal"]["step"], inputs["step"]);
            assert_eq!(result["journal"]["coglet"], env.coglet);
            assert_eq!(
                result["journal"]["engine"]["policy"],
                coglet_engine_wamr::COMPUTE_MODE
            );
            assert!(result["journal"]["usage"]["compute"].as_u64().unwrap() > 0);
            assert_eq!(service.records(), &[result["journal"].clone()]);
            assert_eq!(service.queued(), 0);
            result["journal"].clone()
        };
        applied(&env.simple("hub.stop").await);
        drop(shared);
        env.restart_handler().await;
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("stopped".into(), json!(bundle.tip))
        );
        let recovered = env
            .handler
            .as_ref()
            .unwrap()
            .share_service(&env.coglet)
            .unwrap();
        assert_eq!(
            recovered.lock().unwrap().records(),
            std::slice::from_ref(&journal)
        );
        // Release all handler/service owners before opening the private WAL;
        // the runtime deliberately enforces a single writer even for this read.
        // Session::serve drops its per-stream task set on abort. Those aborts
        // release handler clones asynchronously; wait for actual coordinator
        // retirement rather than racing its single-writer lock.
        let retired = Arc::downgrade(&recovered);
        drop(recovered);
        env.serve.abort();
        let _ = (&mut env.serve).await;
        drop(env.handler.take());
        tokio::time::timeout(Duration::from_secs(5), async {
            while retired.upgrade().is_some() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("all Session request tasks release the coordinator");
        let wal = env
            .config
            .wal_root
            .join(coglet_runtime::digest(env.coglet.as_bytes()))
            .join("state.wal");
        // Weak upgrade fails when the last Arc begins Drop, before its nested
        // store destructor necessarily releases the OS flock. Observe the lock.
        let durable = open_wal_when_unowned(&wal, Duration::from_secs(5))
            .await
            .expect("retired coordinator releases WAL lock");
        assert_eq!(durable.records(), &[journal]);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn first_install_expiry_leaves_no_code_identity_and_new_ref_retries_cleanly() {
    timed!(async {
        for (seed, restart) in [(0x34, false), (0x35, true)] {
            let mut env = Env::new(seed, Options::default()).await.unwrap();
            let first = env.bundle(1, None, &[("marker.txt", b"old")]);
            assert_eq!(env.push(&first).await["result"]["state"], "applied");
            // Fourth sample: immediately before the first managed WAL frame,
            // after construction. The first three authorize and enter callback.
            let clock = env.clock.clone();
            *env.trap.lock().unwrap() = Some((
                env.reads.load(Ordering::SeqCst) + 4,
                Box::new(move || clock.store(DELEGATION_EXPIRES, Ordering::SeqCst)),
            ));
            let rejected = env.install_request(correlation(6000), &first.initial).await;
            denied(&rejected);
            assert!(
                env.trap.lock().unwrap().is_none(),
                "precommit gate executed"
            );
            assert!(
                env.handler
                    .as_ref()
                    .unwrap()
                    .share_service(&env.coglet)
                    .is_none()
            );
            let wal = env
                .config
                .wal_root
                .join(coglet_runtime::digest(env.coglet.as_bytes()))
                .join("state.wal");
            // Current patch/install admission refuses before creating ANY
            // installed private namespace. Opening a nonexistent WAL here would
            // manufacture the very empty artifact this control must forbid.
            assert!(!wal.exists(), "refused install created an unmanaged WAL");
            assert!(
                !wal.parent().unwrap().exists(),
                "refused install created a private namespace"
            );

            env.clock.store(T0, Ordering::SeqCst);
            if restart {
                env.restart_handler().await;
            }
            assert_eq!(
                state(&env.simple("hub.status").await),
                ("stopped".into(), Value::Null)
            );
            // An uninstalled target accepts another root, not a successor base.
            let next = env.bundle(2, None, &[("marker.txt", b"new")]);
            assert_eq!(env.push(&next).await["result"]["state"], "applied");
            let receipt = env.install_request(correlation(6001), &next.initial).await;
            applied(&receipt);
            let shared = env
                .handler
                .as_ref()
                .unwrap()
                .share_service(&env.coglet)
                .unwrap();
            assert_eq!(
                shared.lock().unwrap().managed_setup()["initial_files"]["/code/marker.txt"],
                hex::encode(b"new")
            );
            drop(shared);
            assert_eq!(
                state(&env.simple("hub.status").await),
                ("stopped".into(), json!(next.tip))
            );
            assert_eq!(
                env.install_request(correlation(6002), &next.initial).await["result"],
                receipt["result"]
            );
        }
    });
}

#[cfg(feature = "native-engine")]
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lifecycle_operation_retries_cannot_reverse_later_transitions_after_restart() {
    timed!(async {
        let mut env = Env::new(0x37, Options::default()).await.unwrap();
        pushed_and_installed(&mut env).await;
        let start = env.request("hub.start", json!({}));
        let started = env.call(start.clone()).await;
        applied(&started);
        let stop = env.request("hub.stop", json!({}));
        let stopped = env.call(stop.clone()).await;
        applied(&stopped);
        assert_eq!(env.call(start.clone()).await["result"], started["result"]);
        assert_eq!(state(&env.simple("hub.status").await).0, "stopped");
        env.restart_handler().await;
        let mut timeout_retry = start.clone();
        timeout_retry["timeout_ms"] = json!(299999);
        assert_eq!(env.call(timeout_retry).await["result"], started["result"]);
        assert_eq!(state(&env.simple("hub.status").await).0, "stopped");
        let mut reused = start;
        reused["method"] = json!("hub.stop");
        assert_eq!(error_code(&env.call(reused).await), "conflict");
        applied(&env.simple("hub.start").await);
        env.restart_handler().await;
        assert_eq!(env.call(stop).await["result"], stopped["result"]);
        assert_eq!(state(&env.simple("hub.status").await).0, "running");
        applied(&env.simple("hub.stop").await);
    });
}
