use super::*;

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_original_scope_roundtrip() {
    timed!(async {
        let mut env = Env::new(0x41, Options::receipts()).await.unwrap();
        let (pushed, installed, stopped) = push_install_stop(&mut env).await;
        for (original, state) in [(&installed, "applied"), (&stopped, "applied")] {
            let id = operation_id(original);
            let polled = receipt_of(&mut env, &id).await;
            // The device returns the very receipt it committed at admission.
            assert_eq!(result_of(&polled), original["result"], "{polled}");
            assert_eq!(polled["result"]["state"], state);
            assert_eq!(polled["result"]["error"], Value::Null);
            coglet_runtime::validate("hub-receipt-applied", &polled["result"]).unwrap();
            // Receipt step is consistent with (<=) status, without atomicity.
            let status = env.simple("hub.status").await;
            assert!(
                status_step(&polled) <= status_step(&status),
                "{polled} {status}"
            );
        }
        // Initial push completed at its own verified quarantine boundary,
        // before install. It does not claim guest execution or a generation.
        let push_id = operation_id(&pushed);
        let polled = receipt_of(&mut env, &push_id).await;
        assert_eq!(result_of(&polled), terminal_initial(&pushed));
        coglet_runtime::validate("hub-receipt-applied", &polled["result"]).unwrap();
        // The receipt carries no applied generation or commit: exactly the four
        // frozen receipt fields.
        let mut keys: Vec<_> = polled["result"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        keys.sort();
        assert_eq!(keys, ["error", "operation_id", "state", "step"]);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_denies_cross_identity() {
    timed!(async {
        let mut env = Env::new(0x42, Options::receipts()).await.unwrap();
        let (pushed, installed, stopped) = push_install_stop(&mut env).await;
        let (actor, other_actor) = (env.actor.clone(), env.other_actor.clone());
        let never = correlation(777_777);
        let identities: [(&str, &str, Option<&str>); 4] = [
            ("another ticket", &actor, Some(OTHER_TICKET)),
            ("no ticket", &actor, None),
            ("another actor", &other_actor, Some(TICKET)),
            // May poll receipts but holds no grant for the original method.
            ("no original-method grant", &actor, Some(NARROW_TICKET)),
        ];
        for original in [&pushed, &installed, &stopped] {
            let id = operation_id(original);
            for (label, who, ticket) in identities {
                let known = receipt_as(&mut env, &id, who, ticket).await;
                let unknown = receipt_as(&mut env, &never, who, ticket).await;
                assert_eq!(error_code(&known), "not_found", "{label}: {known}");
                // Same typed reply as a never-admitted ID: existence is hidden.
                assert_eq!(error_of(&known), error_of(&unknown), "{label}");
            }
        }
        // An unprovisioned actor is denied identically for known and unknown IDs.
        let stranger = format!("hub:{}", key(0xEE, 1).public());
        let id = operation_id(&installed);
        let known = receipt_as(&mut env, &id, &stranger, Some(TICKET)).await;
        let unknown = receipt_as(&mut env, &never, &stranger, Some(TICKET)).await;
        denied(&known);
        assert_eq!(error_of(&known), error_of(&unknown));
        // Another target: the same denial whether or not the ID exists there.
        let other_target = format!("coglet:{}", key(0xEE, 3).public());
        for probe in [&id, &never] {
            let correlation_id = env.next();
            let mut request = env.request_with(
                "hub.receipt",
                correlation_id,
                json!({ "operation_id": probe }),
                &actor,
                Some(TICKET.to_owned()),
            );
            request["target"] = json!(other_target);
            denied(&env.call(request).await);
        }
        // The original caller still reads every receipt.
        for original in [&pushed, &installed, &stopped] {
            let polled = receipt_of(&mut env, &operation_id(original)).await;
            assert_eq!(result_of(&polled), terminal_initial(original));
        }
        // A cross-identity retry of the original method does not borrow it.
        let reused = env.request_with(
            "hub.stop",
            id.clone(),
            json!({}),
            &actor,
            Some(OTHER_TICKET.to_owned()),
        );
        assert_eq!(error_code(&env.call(reused).await), "conflict");
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_survives_restart() {
    timed!(async {
        let mut env = Env::new(0x43, Options::receipts()).await.unwrap();
        let (pushed, installed, stopped) = push_install_stop(&mut env).await;
        let before_status = env.simple("hub.status").await["result"].clone();
        env.restart_handler().await;
        for original in [&pushed, &installed, &stopped] {
            let polled = receipt_of(&mut env, &operation_id(original)).await;
            assert_eq!(result_of(&polled), terminal_initial(original), "{polled}");
        }
        // Original scope survived too: other identities stay denied after restart.
        let (actor, id) = (env.actor.clone(), operation_id(&installed));
        let other = receipt_as(&mut env, &id, &actor, Some(OTHER_TICKET)).await;
        assert_eq!(error_code(&other), "not_found");
        assert_eq!(env.simple("hub.status").await["result"], before_status);
        // Initial pre-install completion survives even without any install.
        let mut early = Env::new(0x44, Options::receipts()).await.unwrap();
        let bundle = early.bundle(1, None, &[]);
        let completed = early.push(&bundle).await;
        applied(&completed);
        let terminal = result_of(&receipt_of(&mut early, &operation_id(&completed)).await);
        assert_eq!(terminal, completed["result"]);
        patch_receipt_custody::assert_no_private_state(&early);
        early.restart_handler().await;
        let polled = receipt_of(&mut early, &operation_id(&completed)).await;
        assert_eq!(result_of(&polled), terminal);
        assert_eq!(polled["result"]["step"], 0);
        patch_receipt_custody::assert_no_private_state(&early);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_identical_retry_no_reexecute() {
    timed!(async {
        let mut env = Env::new(0x45, Options::receipts()).await.unwrap();
        let (_, installed, _) = push_install_stop(&mut env).await;
        let stop = env.request("hub.stop", json!({}));
        let first = env.call(stop.clone()).await;
        applied(&first);
        let status = env.simple("hub.status").await["result"].clone();
        for _ in 0..2 {
            assert_eq!(env.call(stop.clone()).await["result"], first["result"]);
        }
        env.restart_handler().await;
        assert_eq!(env.call(stop.clone()).await["result"], first["result"]);
        let polled = receipt_of(&mut env, &operation_id(&first)).await;
        assert_eq!(result_of(&polled), first["result"]);
        assert_eq!(env.simple("hub.status").await["result"], status);
        // Retrying the install under its original ID returns the original receipt.
        let again = env
            .install_request(operation_id(&installed), &installed_ref(&env).await)
            .await;
        assert_eq!(again["result"], installed["result"]);
    });
}

/// The signed initial ref accepted for the primary coglet (for install retries).
async fn installed_ref(env: &Env) -> Value {
    env.handler
        .as_ref()
        .unwrap()
        .share_service(&env.coglet)
        .map(|s| s.lock().unwrap().managed_identity().unwrap()["initial"].clone())
        .unwrap_or_else(|| panic!("service not open"))
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_conflicting_intent_typed() {
    timed!(async {
        let mut env = Env::new(0x46, Options::receipts()).await.unwrap();
        let (_, _, stopped) = push_install_stop(&mut env).await;
        let id = operation_id(&stopped);
        let actor = env.actor.clone();
        // Same ID, different method.
        let as_start = env.request_with(
            "hub.start",
            id.clone(),
            json!({}),
            &actor,
            Some(TICKET.to_owned()),
        );
        assert_eq!(error_code(&env.call(as_start).await), "conflict");
        // Same ID, same method, different ticket scope.
        let other_ticket = env.request_with(
            "hub.stop",
            id.clone(),
            json!({}),
            &actor,
            Some(OTHER_TICKET.to_owned()),
        );
        assert_eq!(error_code(&env.call(other_ticket).await), "conflict");
        // Neither conflict changed the original receipt.
        let polled = receipt_of(&mut env, &id).await;
        assert_eq!(result_of(&polled), stopped["result"]);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_install_retry_cannot_borrow_scope_or_reuse_stop_id() {
    timed!(async {
        let mut env = Env::new(0x4b, Options::receipts()).await.unwrap();
        let (_, installed, stopped) = push_install_stop(&mut env).await;
        let initial = installed_ref(&env).await;
        let delegation = env.delegation();
        let actor = env.actor.clone();
        for restart in [false, true] {
            if restart {
                env.restart_handler().await;
            }
            for (id, ticket) in [
                (operation_id(&installed), OTHER_TICKET),
                (operation_id(&stopped), TICKET),
            ] {
                let request = env.request_with(
                    "hub.install",
                    id,
                    json!({"initial":initial,"delegation":delegation}),
                    &actor,
                    Some(ticket.to_owned()),
                );
                let reply = env.call(request).await;
                assert_eq!(error_code(&reply), "conflict", "{reply}");
            }
            assert_eq!(
                result_of(&receipt_of(&mut env, &operation_id(&installed)).await),
                installed["result"]
            );
        }
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_queued_never_applied_without_boundary() {
    timed!(async {
        use patch_receipt_custody as custody;
        let mut env = Env::new(0x47, Options::receipts()).await.unwrap();
        // Fail the actual preinstall completion transaction AFTER verification.
        // Durable admission remains, but staging/audit/terminal receipt roll back.
        custody::hold_completion(&env);
        let bundle = env.bundle(1, None, &[]);
        let request = custody::request(&mut env, &bundle);
        let response = custody::send(&env, &request, &bundle).await;
        assert_eq!(error_code(&response), "unavailable", "{response}");
        let id = request["correlation_id"].as_str().unwrap();
        let original = custody::original(&env, &request, &bundle);
        let queued = result_of(&receipt_of(&mut env, id).await);
        assert_eq!(queued["state"], "queued");
        assert_eq!(queued["operation_id"], id);
        assert!(queued["step"].is_null() && queued["error"].is_null());
        for _ in 0..2 {
            assert_eq!(result_of(&receipt_of(&mut env, id).await), queued);
            assert_eq!(custody::original(&env, &request, &bundle), original);
            let db = custody::db(&env);
            for table in [
                "proto_patch_staging",
                "proto_patch_audit",
                "proto_patch_watermarks",
            ] {
                let count: i64 = db
                    .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                    .unwrap();
                assert_eq!(count, 0, "rolled-back {table} must not publish completion");
            }
            assert_eq!(
                env.simple("hub.status").await["result"]["live_tree"],
                Value::Null
            );
            custody::assert_no_private_state(&env);
            env.restart_handler().await;
        }
        // An unknown ID never becomes a fabricated queued/applied receipt.
        let unknown = receipt_of(&mut env, &correlation(424_242)).await;
        assert_eq!(error_code(&unknown), "not_found");
        custody::release_completion(&env);
        let terminal = wait_applied(&mut env, id).await;
        assert_eq!(terminal["operation_id"], id);
        assert_eq!(terminal["step"], 0);
        assert_eq!(custody::original(&env, &request, &bundle), original);
        let audit = custody::audit(&env, &request, &bundle, &terminal);
        custody::assert_no_private_state(&env);
        env.restart_handler().await;
        assert_eq!(result_of(&receipt_of(&mut env, id).await), terminal);
        assert_eq!(custody::audit(&env, &request, &bundle, &terminal), audit);
        applied(&env.install(&bundle.initial, &env.delegation()).await);
        let status = env.simple("hub.status").await;
        assert_eq!(status["result"]["live_tree"], bundle.tip);
        assert_eq!(status["result"]["generation"], 1);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn installed_push_original_id_queued_then_applied() {
    timed!(async {
        let options = Options::receipts();
        let mut env = Env::new(0x48, options).await.unwrap();
        let (initial, installed) = pushed_and_installed(&mut env).await;
        use patch_receipt_custody as custody;
        let bundle = env.bundle(2, Some(&initial.tip), &[("revision", b"queued successor")]);
        let request = custody::request(&mut env, &bundle);
        let original_id = request["correlation_id"].as_str().unwrap();
        let attempts = custody::interrupt_installed_completion(&mut env, original_id).await;
        let interrupted = env
            .session
            .patch(request.clone(), &mut bundle.bytes.as_slice())
            .await;
        assert!(
            interrupted.is_err(),
            "panic before terminal reply must reset the stream"
        );
        assert!(attempts.load(Ordering::SeqCst) > 0);
        assert_eq!(custody::sql_receipt(&env, original_id)["state"], "queued");
        let original = custody::original(&env, &request, &bundle);
        let wal = env.retire_handler().await;
        let (before, cuts) = custody::cuts(&wal);
        assert!(
            cuts.is_empty(),
            "genuinely pre-effect, not a queued SQL mirror"
        );
        assert!(before["managed"]["operations"].get(original_id).is_none());
        assert_eq!(before["managed"]["live_commit"], initial.tip);
        assert_eq!(before["managed"]["code_pending"], true);
        env.reopen_handler(true).await;
        let recovered = custody::wait_terminal_sql(&env, original_id).await;
        applied(&installed);
        assert_eq!(recovered["state"], "applied");
        assert_eq!(recovered["operation_id"], original_id);
        assert_eq!(custody::original(&env, &request, &bundle), original);
        let audit = custody::audit(&env, &request, &bundle, &recovered);
        let mut terminal = Value::Null;
        for _ in 0..2 {
            let polled = receipt_of(&mut env, original_id).await;
            let result = result_of(&polled);
            assert_eq!(result["state"], "applied", "{polled}");
            assert_eq!(result["operation_id"], original_id);
            if terminal.is_null() {
                terminal = result.clone();
            } else {
                assert_eq!(terminal, result);
            }
            assert_eq!(
                state(&env.simple("hub.status").await),
                ("stopped".into(), json!(bundle.tip))
            );
            assert_eq!(result, recovered);
            assert_eq!(custody::original(&env, &request, &bundle), original);
            assert_eq!(custody::audit(&env, &request, &bundle, &result), audit);
            assert_eq!(env.simple("hub.status").await["result"]["generation"], 2);
            env.restart_handler().await;
        }
        let wal = env.retire_handler().await;
        let (after, cuts) = custody::cuts(&wal);
        assert_eq!(
            after["managed"]["code_pending"], false,
            "autonomous recovery clears the admission fence"
        );
        assert_eq!(cuts.len(), 1);
        assert_eq!(cuts[0]["operation_id"], original_id);
        assert_eq!(
            cuts[0]["patch"],
            coglet_proto::manage_patch::Patch::decode(&bundle.bytes)
                .unwrap()
                .value()
                .clone()
        );
        assert_eq!(
            after["managed"]["operations"][original_id]["receipt"],
            recovered
        );
        env.reopen_handler(true).await;
        // A historical install retry cannot overwrite the new live code.
        let delegation = env.delegation();
        let reply = env.install(&initial.initial, &delegation).await;
        assert_eq!(
            result_of(&reply),
            result_of(&installed),
            "exact original install retry returns its retained receipt"
        );
        assert_eq!(state(&env.simple("hub.status").await).1, bundle.tip);
        let wal = env.retire_handler().await;
        let (retried, retried_cuts) = custody::cuts(&wal);
        assert_eq!(retried_cuts, cuts);
        assert_eq!(retried["completed_segments"], after["completed_segments"]);
    });
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hub_receipt_request_validation_and_fixtures() {
    timed!(async {
        let mut env = Env::new(0x49, Options::receipts()).await.unwrap();
        let (_, installed, _) = push_install_stop(&mut env).await;
        let id = operation_id(&installed);
        // The frozen hub-receipt-* corpus consists of response-schema cases,
        // not RPC envelopes. In particular, '*-unknown' adds an unknown FIELD;
        // it is not a lookup of an unknown operation ID. Validate the unchanged
        // corpus and separately validate actual receiver responses below.
        let fixtures: Value =
            serde_json::from_str(include_str!("../../../../spec/fixtures/hub/cases.json")).unwrap();
        let cases: Vec<_> = fixtures
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["name"].as_str().unwrap().starts_with("hub-receipt-"))
            .collect();
        assert!(!cases.is_empty());
        for case in cases {
            let valid =
                coglet_runtime::validate(case["type"].as_str().unwrap(), &case["value"]).is_ok();
            assert_eq!(valid, case["valid"].as_bool().unwrap(), "{}", case["name"]);
        }
        let polled = receipt_of(&mut env, &id).await;
        coglet_runtime::validate("hub-receipt-applied", &polled["result"]).unwrap();
        let unknown = receipt_of(&mut env, &correlation(424_249)).await;
        assert_eq!(error_code(&unknown), "not_found", "{unknown}");
        // Exercise the actual receiver directly for malformed envelopes: Session
        // validates outgoing requests and would otherwise hide receiver bugs.
        use coglet_proto::transport::{OperationHandler, RequestContext};
        let context = || RequestContext {
            invocation: std::sync::Arc::new(()),
            peer: env.config.hub,
            local: env.config.device,
            deadline: tokio::time::Instant::now() + Duration::from_secs(5),
        };
        let handler = env.handler.as_ref().unwrap().clone();
        let receiver_context = context();
        let correlation_id = env.next();
        let actor = env.actor.clone();
        let mut missing = env.request_with(
            "hub.receipt",
            correlation_id,
            json!({}),
            &actor,
            Some(TICKET.to_owned()),
        );
        missing["params"] = json!({});
        let frame = handler.handle(receiver_context.clone(), missing).await;
        assert_eq!(error_code(&frame), "invalid_argument", "{frame}");
        let correlation_id = env.next();
        let mut bad_id = env.request_with(
            "hub.receipt",
            correlation_id,
            json!({"operation_id": "not-a-correlation-id"}),
            &actor,
            Some(TICKET.to_owned()),
        );
        bad_id["params"]["operation_id"] = json!("nope");
        let frame = handler.handle(receiver_context.clone(), bad_id).await;
        assert_eq!(error_code(&frame), "invalid_argument", "{frame}");
        let correlation_id = env.next();
        let mut no_context = env.request_with(
            "hub.receipt",
            correlation_id,
            json!({ "operation_id": id }),
            &actor,
            None,
        );
        no_context.as_object_mut().unwrap().remove("context");
        let frame = handler.handle(receiver_context, no_context).await;
        assert_eq!(error_code(&frame), "invalid_argument", "{frame}");
    });
}
