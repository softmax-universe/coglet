use super::*;

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_preinstall_original_push_completes_before_install() {
    timed!(async {
        let mut env = Env::new(0x51, Options::receipts()).await.unwrap();
        let bundle = env.bundle(1, None, &[]);
        let pushed = env.push(&bundle).await;
        let id = operation_id(&pushed);
        let mut terminal = Value::Null;
        for _ in 0..200 {
            let receipt = receipt_of(&mut env, &id).await;
            let found = result_of(&receipt);
            assert_eq!(found["operation_id"], id);
            if found["state"] == "applied" {
                terminal = found;
                break;
            }
            assert_eq!(found["state"], "queued", "{receipt}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            terminal["state"], "applied",
            "original preinstall push never completed"
        );
        let status = env.simple("hub.status").await;
        assert_eq!(status["result"]["live_tree"], Value::Null);
        assert_eq!(status["result"]["step"], 0);
        assert_eq!(terminal["step"], 0);
        assert!(terminal.get("generation").is_none());
        assert_eq!(result_of(&receipt_of(&mut env, &id).await), terminal);
        let delegation = env.delegation();
        applied(&env.install(&bundle.initial, &delegation).await);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_original_push_retry_retains_single_boundary() {
    timed!(async {
        let mut env = Env::new(0x52, Options::receipts()).await.unwrap();
        let bundle = env.bundle(1, None, &[]);
        let request = env.request(
            "manage.patch",
            json!({
                "size":bundle.bytes.len(),
                "sha256":hex::encode(Sha256::digest(&bundle.bytes))
            }),
        );
        let first = env
            .session
            .patch(request.clone(), &mut bundle.bytes.as_slice())
            .await
            .unwrap();
        let id = operation_id(&first);
        let terminal = result_of(&receipt_of(&mut env, &id).await);
        assert_eq!(terminal["state"], "applied");
        let before_original = patch_receipt_custody::original(&env, &request, &bundle);
        let before_audit = patch_receipt_custody::audit(&env, &request, &bundle, &terminal);
        for restart in [false, true] {
            if restart {
                env.restart_handler().await;
            }
            let retry = env
                .session
                .patch(request.clone(), &mut bundle.bytes.as_slice())
                .await
                .unwrap();
            assert_eq!(result_of(&retry), terminal);
            assert_eq!(
                patch_receipt_custody::original(&env, &request, &bundle),
                before_original
            );
            assert_eq!(
                patch_receipt_custody::audit(&env, &request, &bundle, &terminal),
                before_audit
            );
            let db = patch_receipt_custody::db(&env);
            for (table, expected) in [
                ("proto_patch_audit", 1),
                ("proto_patch_operations", 1),
                // Preinstall generation is retained by staging; the separate
                // watermark row is created only by installed-code completion.
                ("proto_patch_watermarks", 0),
                ("proto_patch_staging", 1),
            ] {
                let count: i64 = db
                    .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                    .unwrap();
                assert_eq!(count, expected, "{table}");
            }
            let (generation, revision, operation_id): (String, String, String) = db
                .query_row(
                    "SELECT generation,revision,operation_id FROM proto_patch_staging",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!(
                (generation, revision, operation_id),
                ("1".into(), bundle.tip.clone(), id.clone())
            );
            patch_receipt_custody::assert_no_private_state(&env);
            assert_eq!(
                env.simple("hub.status").await["result"]["live_tree"],
                Value::Null
            );
        }
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_constructor_refuses_missing_recovery_runtime() {
    timed!(async {
        let env = Env::new(0x53, Options::receipts()).await.unwrap();
        let config = env.config.clone();
        let authority = Authority::open(env.root.join("authority.sqlite")).unwrap();
        let error = std::thread::spawn(move || {
            DeviceHandler::new(config, authority, validator_path(), Arc::new(|| Some(T0)))
                .err()
                .expect("startup must not silently skip durable recovery")
        })
        .join()
        .unwrap();
        assert_eq!(error, "device recovery requires an active Tokio runtime");
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_pending_recovery_selects_current_original_intent() {
    timed!(async {
        use patch_receipt_custody as custody;
        let mut env = Env::new(0x54, Options::receipts()).await.unwrap();
        let (installed, _) = pushed_and_installed(&mut env).await;
        // Actual WAL effects complete, but SQL terminal publication fails. Two
        // original intents must reconcile their OWN WAL outcomes on reopen.
        custody::hold_completion(&env);
        let second = env.bundle(2, Some(&installed.tip), &[("v", b"2")]);
        let third = env.bundle(3, Some(&second.tip), &[("v", b"3")]);
        let mut originals = Vec::new();
        for patch in [&second, &third] {
            let request = custody::request(&mut env, patch);
            let reply = custody::send(&env, &request, patch).await;
            assert_eq!(error_code(&reply), "unavailable", "{reply}");
            let id = request["correlation_id"].as_str().unwrap();
            assert_eq!(custody::sql_receipt(&env, id)["state"], "queued");
            // Receipt reads correctly prefer the already durable WAL outcome
            // even while its SQL mirror is still queued.
            assert_eq!(
                result_of(&receipt_of(&mut env, id).await)["state"],
                "applied"
            );
            originals.push((request.clone(), custody::original(&env, &request, patch)));
        }
        let wal = env.retire_handler().await;
        let (before, before_cuts) = custody::cuts(&wal);
        assert_eq!(before_cuts.len(), 2);
        let receipts: Vec<_> = originals
            .iter()
            .zip([&second, &third])
            .map(|((r, original), patch)| {
                let id = r["correlation_id"].as_str().unwrap();
                let matching: Vec<_> = before_cuts
                    .iter()
                    .filter(|cut| cut["operation_id"] == id)
                    .collect();
                assert_eq!(
                    matching.len(),
                    1,
                    "one actual original code cut per operation"
                );
                let cut = matching[0];
                assert_eq!(
                    cut["patch"],
                    *coglet_proto::manage_patch::Patch::decode(&patch.bytes)
                        .unwrap()
                        .value()
                );
                assert_eq!(cut["intent"], original["digest"]);
                assert_eq!(cut["router"], env.hub.id().to_string());
                assert_eq!(cut["target"], env.coglet);
                assert_eq!(
                    cut["scope"],
                    json!({"actor":env.actor,"ticket":env.ticket,"method":"manage.patch"})
                );
                let receipt = before["managed"]["operations"][id]["receipt"].clone();
                assert_eq!(receipt["state"], "applied");
                assert_eq!(receipt["operation_id"], id);
                receipt
            })
            .collect();
        custody::release_completion(&env);
        env.reopen_handler(true).await;
        tokio::time::timeout(Duration::from_secs(15), async {
            while originals.iter().any(|(r, _)| {
                custody::sql_receipt(&env, r["correlation_id"].as_str().unwrap())["state"]
                    == "queued"
            }) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("original SQL mirrors must recover");
        for (((request, original), patch), terminal) in
            originals.iter().zip([&second, &third]).zip(&receipts)
        {
            let id = request["correlation_id"].as_str().unwrap();
            assert_eq!(wait_applied(&mut env, id).await, *terminal);
            assert_eq!(custody::original(&env, request, patch), *original);
            custody::audit(&env, request, patch, terminal);
        }
        let store = coglet_proto::authority::patches::PatchStore::new(
            Authority::open(env.root.join("authority.sqlite")).unwrap(),
        )
        .unwrap();
        assert!(
            store
                .pending(env.hub.id(), &env.coglet, 0)
                .unwrap()
                .is_empty()
        );
        let status = env.simple("hub.status").await;
        assert_eq!(status["result"]["live_tree"], third.tip);
        assert_eq!(status["result"]["generation"], 3);
        let wal = env.retire_handler().await;
        let (after, after_cuts) = custody::cuts(&wal);
        assert_eq!(
            after_cuts, before_cuts,
            "SQL recovery must not add another code cut"
        );
        for (request, _) in &originals {
            let id = request["correlation_id"].as_str().unwrap();
            assert_eq!(
                after["managed"]["operations"][id],
                before["managed"]["operations"][id]
            );
        }
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn patch_recovery_retirement_waits_for_detached_clock_owner() {
    timed!(async {
        let mut env = Env::new(0x73, Options::receipts()).await.unwrap();
        let old_reads = Arc::downgrade(&env.reads);
        // Model the exact ownership retained by resume_manage_patches after
        // upgrading its Weak<Inner> and moving it into a blocking worker.
        let old_handler = env.handler.as_ref().unwrap().clone();
        let (release, held) = std::sync::mpsc::channel();
        let worker = tokio::task::spawn_blocking(move || {
            held.recv().unwrap();
            drop(old_handler);
        });
        let mut retirement = Box::pin(patch_receipt_custody::retire_before_patch_recovery(
            &mut env,
        ));
        tokio::time::timeout(
            Duration::from_secs(5),
            std::future::poll_fn(|cx| {
                let result = std::future::Future::poll(retirement.as_mut(), cx);
                assert!(result.is_pending(), "detached owner was not retired");
                // The fixture reference is gone; only the old clock closure owns
                // this counter. Retirement must still be pending at that boundary.
                if old_reads.strong_count() == 1 {
                    std::task::Poll::Ready(())
                } else {
                    std::task::Poll::Pending
                }
            }),
        )
        .await
        .unwrap();
        release.send(()).unwrap();
        worker.await.unwrap();
        retirement.await;
        assert_eq!(old_reads.strong_count(), 0);
        assert_eq!(env.reads.load(Ordering::SeqCst), 0);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_preinstall_rechecks_authority_after_queued_admission() {
    timed!(async {
        // Expired signed delegation, revoked delegation, and a new signed
        // delegation that disagrees with the device's pinned generation.
        for mode in 0..3u8 {
            let mut env = Env::new(0x70 + mode, Options::receipts()).await.unwrap();
            use patch_receipt_custody as custody;
            custody::hold_completion(&env);
            let bundle = env.bundle(1, None, &[]);
            let request = custody::request(&mut env, &bundle);
            let id = request["correlation_id"].as_str().unwrap().to_owned();
            let reply = custody::send(&env, &request, &bundle).await;
            assert_eq!(error_code(&reply), "unavailable", "{reply}");
            assert_eq!(
                result_of(&receipt_of(&mut env, &id).await)["state"],
                "queued"
            );
            let original = custody::original(&env, &request, &bundle);
            // A real failed completion transaction rolls back ALL publication.
            // Retire that owner before changing authority, then exercise the
            // production startup drain against the original admitted request.
            custody::retire_before_patch_recovery(&mut env).await;
            let authority = Authority::open(env.root.join("authority.sqlite")).unwrap();
            let renewed = Env::delegation_for(
                &env.coglet_key,
                &env.coglet,
                env.hub.id().to_string(),
                env.endpoint.id().to_string(),
                DELEGATION_GEN + 1,
                T0 + 100_000,
                &Options::receipts().delegation_methods,
            );
            match mode {
                0 => env.clock.store(DELEGATION_EXPIRES, Ordering::SeqCst),
                1 => authority
                    .revoke_delegation(env.hub.id(), &env.coglet)
                    .unwrap(),
                _ => authority
                    .replace_delegation(
                        env.hub.id(),
                        env.endpoint.id(),
                        &env.coglet,
                        &renewed,
                        || Some(T0),
                    )
                    .unwrap(),
            }
            // The old recovery owner is gone and authority is now invalid.
            // Only the new handler can consume the queued original.
            custody::release_completion(&env);
            custody::reopen_after_patch_attempt(&mut env).await;
            let terminal = custody::wait_terminal_sql(&env, &id).await;
            assert_eq!(terminal["state"], "failed", "mode {mode}");
            assert_eq!(terminal["error"]["code"], "permission_denied");
            let audit = custody::audit(&env, &request, &bundle, &terminal);
            let db = custody::db(&env);
            for table in ["proto_patch_staging", "proto_patch_watermarks"] {
                assert_eq!(
                    db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                        .get::<_, i64>(0))
                        .unwrap(),
                    0,
                    "mode {mode}: {table}"
                );
            }
            assert_eq!(custody::sql_receipt(&env, &id), terminal);
            assert_eq!(custody::original(&env, &request, &bundle), original);
            custody::assert_no_private_state(&env);
            // Receipt and install authorization are independently denied: a
            // queued original is not permission to disclose or activate it.
            denied(&receipt_of(&mut env, &id).await);
            let proof = env.delegation();
            denied(&env.install(&bundle.initial, &proof).await);
            {
                if mode != 2 {
                    authority
                        .replace_delegation(
                            env.hub.id(),
                            env.endpoint.id(),
                            &env.coglet,
                            &renewed,
                            || Some(env.clock.load(Ordering::SeqCst)),
                        )
                        .unwrap();
                }
                env.config
                    .targets
                    .get_mut(&env.coglet)
                    .unwrap()
                    .delegation_generation = DELEGATION_GEN + 1;
            }
            env.retire_handler().await;
            env.reopen_handler(true).await;
            // New pins may authorize NEW work, never resurrect the terminal
            // original or rewrite its frozen generation.
            assert_eq!(custody::sql_receipt(&env, &id), terminal);
            assert_eq!(custody::audit(&env, &request, &bundle, &terminal), audit);
            assert_eq!(custody::original(&env, &request, &bundle), original);
            let fresh = env.bundle(2, None, &[("renewed", b"new authority")]);
            let fresh_request = custody::request(&mut env, &fresh);
            let fresh_reply = custody::send(&env, &fresh_request, &fresh).await;
            applied(&fresh_reply);
            assert_ne!(operation_id(&fresh_reply), id);
            assert_eq!(custody::sql_receipt(&env, &id), terminal);
            assert_eq!(custody::audit(&env, &request, &bundle, &terminal), audit);
            assert_eq!(custody::original(&env, &request, &bundle), original);
            assert_eq!(
                db.query_row(
                    "SELECT count(*) FROM proto_patch_audit WHERE operation_id=?1",
                    [&id],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
                1
            );
            assert_eq!(
                db.query_row("SELECT operation_id FROM proto_patch_staging", [], |r| {
                    r.get::<_, String>(0)
                })
                .unwrap(),
                operation_id(&fresh_reply)
            );
            custody::assert_no_private_state(&env);
            assert_eq!(
                env.simple("hub.status").await["result"]["live_tree"],
                Value::Null
            );
        }
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_preinstall_superseded_original_never_borrows_new_boundary() {
    timed!(async {
        use patch_receipt_custody as custody;
        let mut env = Env::new(0x73, Options::receipts()).await.unwrap();
        let old = env.bundle(1, None, &[]);
        let old_request = custody::request(&mut env, &old);
        let old_id = old_request["correlation_id"].as_str().unwrap().to_owned();
        custody::hold_original_completion(&env, &old_id);
        let failed_reply = custody::send(&env, &old_request, &old).await;
        assert_eq!(error_code(&failed_reply), "unavailable");
        assert_eq!(custody::sql_receipt(&env, &old_id)["state"], "queued");
        let original_old = custody::original(&env, &old_request, &old);
        custody::assert_no_private_state(&env);
        // A preinstall successor is a higher-generation ROOT, not a delta
        // against an uninstalled staging tree. Only install consumes staging.
        let latest = env.bundle(2, None, &[("revision", b"two")]);
        let new_request = custody::request(&mut env, &latest);
        let reply = custody::send(&env, &new_request, &latest).await;
        applied(&reply);
        let new_id = operation_id(&reply);
        let terminal = result_of(&receipt_of(&mut env, &new_id).await);
        let original_new = custody::original(&env, &new_request, &latest);
        let audit_new = custody::audit(&env, &new_request, &latest, &terminal);
        assert_eq!(custody::sql_receipt(&env, &old_id)["state"], "queued");
        env.retire_handler().await;
        custody::release_completion(&env);
        env.reopen_handler(true).await;
        let refused = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let receipt = custody::sql_receipt(&env, &old_id);
                if receipt["state"] != "queued" {
                    break receipt;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(refused["state"], "failed");
        assert_eq!(refused["operation_id"], old_id);
        assert_eq!(refused["error"]["code"], "conflict");
        assert_eq!(result_of(&receipt_of(&mut env, &old_id).await), refused);
        let audit_old = custody::audit(&env, &old_request, &old, &refused);
        for _ in 0..2 {
            assert_eq!(result_of(&receipt_of(&mut env, &new_id).await), terminal);
            assert_eq!(result_of(&receipt_of(&mut env, &old_id).await), refused);
            assert_eq!(custody::original(&env, &old_request, &old), original_old);
            assert_eq!(custody::original(&env, &new_request, &latest), original_new);
            assert_eq!(
                custody::audit(&env, &old_request, &old, &refused),
                audit_old
            );
            assert_eq!(
                custody::audit(&env, &new_request, &latest, &terminal),
                audit_new
            );
            let db = custody::db(&env);
            let staged: (String, String, String) = db
                .query_row(
                    "SELECT operation_id,generation,revision FROM proto_patch_staging",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!(staged, (new_id.clone(), "2".into(), latest.tip.clone()));
            assert_eq!(
                db.query_row("SELECT count(*) FROM proto_patch_audit", [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                2
            );
            custody::assert_no_private_state(&env);
            env.restart_handler().await;
        }
        let proof = env.delegation();
        let rejected = env.install(&old.initial, &proof).await;
        denied(&rejected);
        applied(&env.install(&latest.initial, &proof).await);
        let status = env.simple("hub.status").await;
        assert_eq!(status["result"]["live_tree"], latest.tip);
        assert_eq!(status["result"]["generation"], 2);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_git_and_lifecycle_ids_conflict_across_ledgers_and_restart() {
    timed!(async {
        let mut env = Env::new(0x74, Options::receipts()).await.unwrap();
        let initial = env.bundle(1, None, &[]);
        let push = env.push(&initial).await;
        let push_id = operation_id(&push);
        let original = wait_applied(&mut env, &push_id).await;
        let collision = env.install_request(push_id.clone(), &initial.initial).await;
        assert_eq!(error_code(&collision), "conflict", "{collision}");
        assert_eq!(result_of(&receipt_of(&mut env, &push_id).await), original);
        let proof = env.delegation();
        let install = env.install(&initial.initial, &proof).await;
        applied(&install);
        let stopped = env.simple("hub.stop").await;
        applied(&stopped);
        let next = env.bundle(2, Some(&initial.tip), &[("revision", b"next")]);
        for reopen in [false, true] {
            if reopen {
                env.restart_handler().await;
            }
            for receipt in [&install, &stopped] {
                let id = operation_id(receipt);
                let wal = env
                    .config
                    .wal_root
                    .join(coglet_runtime::digest(env.coglet.as_bytes()))
                    .join("state.wal");
                let before = std::fs::read(&wal).unwrap();
                let request = env.request_with("manage.patch", id.clone(),
                    json!({"size":next.bytes.len(),"sha256":hex::encode(Sha256::digest(&next.bytes))}),
                    &env.actor, Some(env.ticket.clone()));
                let result = env
                    .session
                    .patch(request, &mut next.bytes.as_slice())
                    .await
                    .unwrap();
                assert_eq!(error_code(&result), "conflict", "{result}");
                assert_eq!(
                    result_of(&receipt_of(&mut env, &id).await),
                    receipt["result"]
                );
                assert_eq!(std::fs::read(&wal).unwrap(), before);
            }
            let conflict = env.install_request(push_id.clone(), &initial.initial).await;
            assert_eq!(error_code(&conflict), "conflict", "{conflict}");
            assert_eq!(result_of(&receipt_of(&mut env, &push_id).await), original);
        }
        let db = rusqlite::Connection::open(env.root.join("authority.sqlite")).unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM proto_patch_audit", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM proto_patch_operations", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
    });
}
