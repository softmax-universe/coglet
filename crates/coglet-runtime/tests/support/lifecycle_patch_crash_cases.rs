use super::*;

// ---- hub.receipt: original-scope operation receipts -------------------------

/// Actual process death with only a durable queued push present. This proves
/// queued recovery, not ref activation: install has a separate terminal receipt.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_cogletd_sigkill_recovers_original_scope_and_no_duplicate_install() {
    original_push_daemon_crash(false).await;
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn installed_push_crash_reconciles_exactly_once() {
    original_push_daemon_crash(true).await;
}

#[cfg(target_os = "linux")]
async fn original_push_daemon_crash(installed_target: bool) {
    timed!(async {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        use std::time::{SystemTime, UNIX_EPOCH};
        let seed = if installed_target { 0x5a } else { 0x4a };
        let options = Options::receipts();
        let mut env = Env::new(seed, options.clone()).await.unwrap();
        let device_key = key(seed, 4);
        let device = device_key.public();
        // Retain real failed daemon fixtures, not only the parent assertion.
        // Declared before ChildGuard so children are reaped before preservation.
        struct DaemonEvidence(Option<tempfile::TempDir>, bool);
        impl Drop for DaemonEvidence {
            fn drop(&mut self) {
                // timed! drops the future before its timeout assertion panics.
                // Explicit completion retains diagnostics on that path too.
                if !self.1 {
                    let path = self.0.take().unwrap().keep();
                    eprintln!(
                        "failed manage-patch daemon fixture retained: {}",
                        path.display()
                    );
                    for name in ["child.log", "restart.log"] {
                        if let Ok(log) = std::fs::read_to_string(path.join(name)) {
                            eprintln!("{name}:\n{log}");
                        }
                    }
                }
            }
        }
        let mut evidence = DaemonEvidence(Some(tempfile::tempdir().unwrap()), false);
        let root = evidence.0.as_ref().unwrap().path().to_path_buf();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let expires = now.max(T0) + 100_000;
        let delegation = Env::delegation_for(
            &env.coglet_key,
            &env.coglet,
            env.hub.id().to_string(),
            device.to_string(),
            DELEGATION_GEN,
            expires,
            &options.delegation_methods,
        );
        let authority_path = root.join("authority.sqlite");
        {
            let authority = Authority::open(&authority_path).unwrap();
            authority.open_window(Duration::from_secs(60)).unwrap();
            let grants: Vec<_> = METHODS
                .iter()
                .map(|method| Grant {
                    method: (*method).into(),
                    target: Some(env.coglet.clone()),
                    expires,
                    generation: GRANT_GEN,
                })
                .collect();
            let invite = authority
                .issue_invite(env.hub.id(), Duration::from_secs(60), grants.clone())
                .unwrap();
            authority.enroll(env.hub.id(), Some(&invite)).unwrap();
            // Both tickets are authorized, but only the original may read a
            // receipt. This is not a missing-grant negative control.
            for ticket in [&env.ticket, &OTHER_TICKET.to_owned()] {
                let scope = Scope {
                    actor: env.actor.clone(),
                    ticket: Some(ticket.clone()),
                };
                for grant in &grants {
                    authority
                        .provision_scope(env.hub.id(), &scope, grant)
                        .unwrap();
                }
            }
            authority
                .accept_delegation(env.hub.id(), device, &env.coglet, &delegation, || Some(now))
                .unwrap();
        }
        let identity = root.join("identity");
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&identity)
            .unwrap()
            .write_all(&device_key.to_bytes())
            .unwrap();
        let invite = env
            .hub
            .invite(
                device,
                Duration::from_secs(60),
                vec![Grant {
                    method: "hub.health".into(),
                    target: None,
                    expires,
                    generation: 0,
                }],
            )
            .await
            .unwrap();
        let addr = *env.hub.addr().ip_addrs().next().unwrap();
        let config_path = root.join("router.json");
        let mut config = json!({"hub":env.hub.id().to_string(),"device":device.to_string(),
            "identity_path":identity,"authority_path":authority_path,"validator_path":validator_path(),
            "wal_root":root.join("wal"),"quarantine":root.join("quarantine"),
            "catalog":env.config.catalog,"grants":env.config.grants,"targets":{(env.coglet.clone()):{
                "grant_generation":GRANT_GEN,"delegation_generation":DELEGATION_GEN,
                "native_schedule":if NATIVE { json!({"trace_id":"11".repeat(16),"seed":1,"runtime_bytes":8_388_608,"stack_bytes":65_536}) } else { Value::Null }}},
            "kill_switch":env.root.join("kill.json"),"hub_addr":addr,"invite":invite});
        std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
        let log = root.join("child.log");
        let mut child = ChildGuard::spawn(&config_path, &log);
        env.session = child_session(&env.hub, device, &mut child, &log).await;
        assert_eq!(state(&env.simple("hub.status").await).0, "stopped");
        let initial = installed_target.then(|| env.bundle(1, None, &[]));
        let bundle = if let Some(initial) = &initial {
            env.push(initial).await;
            applied(&env.install(&initial.initial, &delegation).await);
            env.bundle(2, Some(&initial.tip), &[("revision", b"two")])
        } else {
            env.bundle(1, None, &[])
        };
        let push_request = env.request(
            "manage.patch",
            json!({"size":bundle.bytes.len(),"sha256":hex::encode(Sha256::digest(&bundle.bytes))}),
        );
        let db = rusqlite::Connection::open(&authority_path).unwrap();
        if installed_target {
            // Test-local SQLite read failure BEFORE reconcile_installed invokes
            // the runtime callback. Keep every real watermark row intact under
            // another name; no signed request or receipt is rewritten. Unlike
            // an audit/terminal-UPDATE fault, this cannot leave an applied WAL
            // effect hidden behind a queued SQL mirror.
            db.execute_batch(
                "BEGIN IMMEDIATE;
                 ALTER TABLE proto_patch_watermarks RENAME TO test_saved_patch_watermarks;
                 CREATE VIEW proto_patch_watermarks AS
                   SELECT hub,target,abs(-9223372036854775808) AS generation
                   FROM test_saved_patch_watermarks
                   UNION ALL
                   SELECT hub,target,abs(-9223372036854775808) AS generation
                   FROM proto_patch_staging;
                 COMMIT;",
            )
            .unwrap();
            let fault = db
                .query_row(
                    "SELECT generation FROM proto_patch_watermarks WHERE hub=?1 AND target=?2",
                    rusqlite::params![env.hub.id().to_string(), env.coglet],
                    |r| r.get::<_, String>(0),
                )
                .unwrap_err();
            assert!(fault.to_string().contains("integer overflow"), "{fault}");
        } else {
            db.execute_batch("CREATE TRIGGER test_hold_patch_audit BEFORE INSERT ON proto_patch_audit BEGIN SELECT RAISE(ABORT,'test daemon completion interruption'); END;").unwrap();
        }
        let push_id = push_request["correlation_id"].as_str().unwrap().to_owned();
        let session = env.session.clone();
        let bytes = bundle.bytes.clone();
        let streamed_request = push_request.clone();
        let mut push =
            tokio::spawn(
                async move { session.patch(streamed_request, &mut bytes.as_slice()).await },
            );
        let reply = (&mut push).await.unwrap().unwrap();
        assert_eq!(error_code(&reply), "unavailable", "{reply}");
        if !installed_target {
            assert_eq!(
                db.query_row("SELECT count(*) FROM proto_patch_staging", [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                0
            );
            assert_eq!(
                db.query_row("SELECT count(*) FROM proto_patch_audit", [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                0
            );
            assert!(
                !root
                    .join("wal")
                    .join(coglet_runtime::digest(env.coglet.as_bytes()))
                    .exists()
            );
        }
        let original = patch_receipt_custody::original_at(
            &env,
            &push_request,
            &bundle,
            &authority_path,
            &device.to_string(),
        );
        let queued = result_of(&receipt_of(&mut env, &push_id).await);
        assert_eq!(queued["state"], "queued");
        assert_eq!(queued["step"], Value::Null);
        if let Some(initial) = &initial {
            let status = env.simple("hub.status").await;
            assert_eq!(status["result"]["live_tree"], initial.tip);
            assert_eq!(status["result"]["generation"], 1);
        }
        child.kill_and_wait();
        if let Some(initial) = &initial {
            let wal = root
                .join("wal")
                .join(coglet_runtime::digest(env.coglet.as_bytes()))
                .join("state.wal");
            let store = coglet_runtime::DurableStore::open(&wal).unwrap();
            let saved = store.state().unwrap();
            assert_eq!(saved["managed"]["code_pending"], true);
            assert!(saved["managed"]["operations"].get(&push_id).is_none());
            assert!(
                saved["completed_segments"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|s| s["code_revision"].is_null())
            );
            assert_eq!(saved["managed"]["live_commit"], initial.tip);
            assert_eq!(saved["managed"]["identity"]["patch"]["generation"], 1);
            assert_eq!(
                db.query_row(
                    "SELECT count(*) FROM proto_patch_audit WHERE operation_id=?1",
                    [&push_id],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap(),
                0
            );
        }
        assert_eq!(
            patch_receipt_custody::original_at(
                &env,
                &push_request,
                &bundle,
                &authority_path,
                &device.to_string()
            ),
            original
        );
        for _ in 0..2000 {
            if env.hub.session(device).await.is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(env.hub.session(device).await.is_none());
        config["invite"] = Value::Null;
        std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
        if installed_target {
            // C2: a view replacing required durable custody must now prevent
            // startup, not be silently recreated or treated as generation zero.
            let refused_log = root.join("restart-custody-refused.log");
            let mut refused = ChildGuard::spawn(&config_path, &refused_log);
            let status = tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    if let Some(status) = refused.0.try_wait().unwrap() {
                        break status;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(status.code(), Some(1));
            assert!(
                std::fs::read_to_string(&refused_log)
                    .unwrap()
                    .contains("authority storage unavailable")
            );
            let receipt: String = db
                .query_row(
                    "SELECT receipt FROM proto_patch_operations WHERE operation_id=?1",
                    [&push_id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(serde_json::from_str::<Value>(&receipt).unwrap(), queued);
            // Restore the EXACT original table/rows, not a zero watermark or
            // new operation. Fresh authenticated startup autonomously completes
            // this same admitted ID with no retransmission or second install.
            db.execute_batch(
                "BEGIN IMMEDIATE;
                 DROP VIEW proto_patch_watermarks;
                 ALTER TABLE test_saved_patch_watermarks RENAME TO proto_patch_watermarks;
                 COMMIT;",
            )
            .unwrap();
        }
        let restart_log = root.join("restart.log");
        let mut restarted = ChildGuard::spawn(&config_path, &restart_log);
        env.session = child_session(&env.hub, device, &mut restarted, &restart_log).await;
        if !installed_target {
            assert_eq!(result_of(&receipt_of(&mut env, &push_id).await), queued);
            denied(&env.install(&bundle.initial, &delegation).await);
        }
        if !installed_target {
            assert_eq!(
                patch_receipt_custody::original_at(
                    &env,
                    &push_request,
                    &bundle,
                    &authority_path,
                    &device.to_string()
                ),
                original
            );
            assert!(
                !root
                    .join("wal")
                    .join(coglet_runtime::digest(env.coglet.as_bytes()))
                    .exists()
            );
            db.execute_batch("DROP TRIGGER test_hold_patch_audit")
                .unwrap();
        }
        let wal = root
            .join("wal")
            .join(coglet_runtime::digest(env.coglet.as_bytes()))
            .join("state.wal");
        // One shared 15s deadline covers receipt readiness and WAL quiescence.
        let (terminal, quiescent_snapshot) = tokio::time::timeout(Duration::from_secs(15), async {
            let terminal = loop {
                let receipt = result_of(&receipt_of(&mut env, &push_id).await);
                if receipt["state"] == "applied" {
                    break receipt;
                }
                assert_eq!(receipt["state"], "queued");
                tokio::time::sleep(Duration::from_millis(10)).await;
            };
            let snapshot = if installed_target {
                // The terminal receipt can precede the final code_pending
                // true->false WAL frame; retain the exact predicate-checked bytes.
                Some(wait_wal_code_fence_released(&wal).await)
            } else {
                None
            };
            (terminal, snapshot)
        })
        .await
        .unwrap();
        assert_eq!(terminal["operation_id"], push_id);
        assert_eq!(terminal["step"], 0);
        assert_eq!(
            env.simple("hub.status").await["result"]["live_tree"],
            if installed_target {
                json!(bundle.tip)
            } else {
                Value::Null
            }
        );
        if installed_target {
            assert_eq!(env.simple("hub.status").await["result"]["generation"], 2);
        }
        let db = rusqlite::Connection::open(&authority_path).unwrap();
        assert_eq!(
            patch_receipt_custody::original_at(
                &env,
                &push_request,
                &bundle,
                &authority_path,
                &device.to_string()
            ),
            original
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM proto_patch_audit WHERE operation_id=?1",
                [&push_id],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
        let (audit_intent, audit_outcome): (String, String) = db
            .query_row(
                "SELECT digest,outcome FROM proto_patch_audit WHERE operation_id=?1",
                [&push_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(audit_intent, original["digest"]);
        assert_eq!(
            serde_json::from_str::<Value>(&audit_outcome).unwrap(),
            terminal
        );
        if !installed_target {
            let staged: (String, String, String) = db
                .query_row(
                    "SELECT operation_id,revision,generation FROM proto_patch_staging",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!(staged, (push_id.clone(), bundle.tip.clone(), "1".into()));
            assert!(
                !root
                    .join("wal")
                    .join(coglet_runtime::digest(env.coglet.as_bytes()))
                    .exists()
            );
        }
        let actor = env.actor.clone();
        let denied = receipt_as(&mut env, &push_id, &actor, Some(OTHER_TICKET)).await;
        let unknown = receipt_as(&mut env, &correlation(424_250), &actor, Some(OTHER_TICKET)).await;
        assert_eq!(error_code(&denied), "not_found", "{denied}");
        assert_eq!(error_of(&denied), error_of(&unknown));
        if installed_target {
            let wal = root
                .join("wal")
                .join(coglet_runtime::digest(env.coglet.as_bytes()))
                .join("state.wal");
            // Preserve main's independently validated complete WAL baseline and
            // the foundation's earlier quiescent-capture witness.
            let before = wal_snapshot::wait_unfenced_wal(&wal, Duration::from_secs(15))
                .await
                .expect("installed recovery fence clear before retry baseline");
            assert_eq!(
                before,
                quiescent_snapshot.expect("installed retry requires exact ready bytes")
            );
            assert_eq!(wal_code_fence_released(&before), Ok(true));
            let retry = env.request_with(
                "manage.patch",
                push_id.clone(),
                json!({
                "size":bundle.bytes.len(),"sha256":hex::encode(Sha256::digest(&bundle.bytes))}),
                &env.actor,
                Some(env.ticket.clone()),
            );
            let retried = env
                .session
                .patch(retry, &mut bundle.bytes.as_slice())
                .await
                .unwrap();
            assert_eq!(result_of(&retried), terminal);
            assert_eq!(
                std::fs::read(&wal).unwrap(),
                before,
                "confirmed update must not append another WAL effect"
            );
            restarted.kill_and_wait();
            let saved = coglet_runtime::DurableStore::open(&wal).unwrap();
            let state = saved.state().unwrap();
            let cuts: Vec<_> = state["completed_segments"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|s| !s["code_revision"].is_null())
                .map(|s| &s["code_revision"])
                .collect();
            assert_eq!(cuts.len(), 1);
            let cut = cuts[0];
            assert_eq!(cut["operation_id"], push_id);
            assert_eq!(cut["intent"], original["digest"]);
            assert_eq!(
                cut["patch"],
                coglet_proto::manage_patch::Patch::decode(&bundle.bytes)
                    .unwrap()
                    .value()
                    .clone()
            );
            assert!(cut["signed_ref"].is_null());
            assert_eq!(cut["router"], env.hub.id().to_string());
            assert_eq!(cut["target"], env.coglet);
            assert_eq!(
                cut["scope"],
                json!({"actor":env.actor,"ticket":env.ticket,"method":"manage.patch"})
            );
            assert_eq!(state["managed"]["code_pending"], false);
            assert_eq!(
                state["managed"]["operations"][&push_id]["receipt"],
                terminal
            );
            evidence.1 = true;
            return;
        }
        let installed = env.install(&bundle.initial, &delegation).await;
        applied(&installed);
        let status = env.simple("hub.status").await;
        assert_eq!(status["result"]["live_tree"], bundle.tip);
        assert_eq!(status["result"]["generation"], 1);
        let id = operation_id(&installed);
        assert_eq!(
            result_of(&receipt_of(&mut env, &id).await),
            installed["result"]
        );
        let wal = root
            .join("wal")
            .join(coglet_runtime::digest(env.coglet.as_bytes()))
            .join("state.wal");
        let before = std::fs::read(&wal).unwrap();
        let retry = env.request_with(
            "hub.install",
            id,
            json!({"initial":bundle.initial,"delegation":delegation}),
            &env.actor,
            Some(env.ticket.clone()),
        );
        assert_eq!(env.call(retry).await["result"], installed["result"]);
        assert_eq!(
            std::fs::read(&wal).unwrap(),
            before,
            "retry must not append another effect"
        );
        // Install and retry cannot change the original terminal push.
        assert_eq!(result_of(&receipt_of(&mut env, &push_id).await), terminal);
        restarted.kill_and_wait();
        evidence.1 = true;
    });
}
