//! Actual encrypted Session -> production receiver -> original Authority SQL.
//! Reopen is handler/store retirement on the same connection, NOT daemon death.
use super::*;
use patch_receipt_custody as custody;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn preinstall_cancel_original_queued_patch_retries_receipts_and_reopen() {
    timed!(async {
        let mut options = Options::receipts();
        options.manage = true;
        options.delegation_methods.push("hub.cancel");
        let mut env = Env::new(0x91, options).await.unwrap();
        // Genuine completion fault holds all code effects, but permits the
        // separate cancelled transaction: no synthetic queued receipt or runtime
        // fault switch. Autonomous completion and cancellation use the SAME writer.
        custody::db(&env).execute_batch("CREATE TRIGGER test_hold_patch_audit BEFORE INSERT ON proto_patch_audit WHEN json_extract(NEW.outcome,'$.state')!='cancelled' BEGIN SELECT RAISE(ABORT,'hold unapplied patch'); END;").unwrap();
        let patch = env.bundle(1, None, &[]);
        let request = custody::request(&mut env, &patch);
        let id = request["correlation_id"].as_str().unwrap().to_owned();
        assert_eq!(
            error_code(&custody::send(&env, &request, &patch).await),
            "unavailable"
        );
        assert_eq!(custody::sql_receipt(&env, &id)["state"], "queued");
        let original = custody::original(&env, &request, &patch);
        custody::assert_no_private_state(&env);
        let authority = Authority::open(env.root.join("authority.sqlite")).unwrap();
        // The other ticket already has manage.patch, and now also hub.cancel;
        // permission absence cannot mask this original-owner negative.
        authority
            .provision_scope(
                env.hub.id(),
                &Scope {
                    actor: env.actor.clone(),
                    ticket: Some(OTHER_TICKET.into()),
                },
                &Grant {
                    method: "hub.cancel".into(),
                    target: Some(env.coglet.clone()),
                    expires: T0 + 100_000,
                    generation: GRANT_GEN,
                },
            )
            .unwrap();
        for candidate in [&id, &"ee".repeat(16)] {
            let mut foreign = env.request("hub.cancel", json!({"operation_id":candidate}));
            foreign["context"]["ticket"] = json!(OTHER_TICKET);
            assert_eq!(error_code(&env.call(foreign).await), "not_found");
        }
        assert_eq!(custody::sql_receipt(&env, &id)["state"], "queued");
        let cancel = env.request("hub.cancel", json!({"operation_id":id}));
        let cancel_id = cancel["correlation_id"].as_str().unwrap().to_owned();
        let reply = env.call(cancel.clone()).await;
        assert!(reply.get("error").is_none(), "{reply}");
        let terminal = result_of(&reply);
        assert_eq!(
            terminal,
            json!({"operation_id":id,"state":"cancelled","step":null,"error":null})
        );
        assert_eq!(result_of(&receipt_of(&mut env, &id).await), terminal);
        assert_eq!(result_of(&receipt_of(&mut env, &cancel_id).await), terminal);
        assert_eq!(result_of(&env.call(cancel.clone()).await), terminal);
        let mut changed = cancel.clone();
        changed["params"]["operation_id"] = json!("ef".repeat(16));
        assert_eq!(error_code(&env.call(changed).await), "conflict");
        let fresh_cancel = env.request("hub.cancel", json!({"operation_id":id}));
        assert_eq!(error_code(&env.call(fresh_cancel).await), "conflict");
        let audit = custody::audit(&env, &request, &patch, &terminal);
        custody::release_completion(&env);
        for _ in 0..2 {
            env.restart_handler().await;
            assert_eq!(result_of(&env.call(cancel.clone()).await), terminal);
            assert_eq!(result_of(&receipt_of(&mut env, &id).await), terminal);
            assert_eq!(result_of(&receipt_of(&mut env, &cancel_id).await), terminal);
            assert_eq!(custody::original(&env, &request, &patch), original);
            assert_eq!(custody::audit(&env, &request, &patch, &terminal), audit);
            custody::assert_no_private_state(&env);
        }
        for (table, expected) in [
            ("proto_patch_audit", 1),
            ("proto_patch_cancellations", 1),
            ("proto_patch_staging", 0),
            ("proto_patch_watermarks", 0),
        ] {
            assert_eq!(
                custody::db(&env)
                    .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                        .get::<_, i64>(0))
                    .unwrap(),
                expected
            );
        }
        // Cancelled root never becomes install authority. Cancel's own ID also
        // cannot be reused as a signed patch admission.
        let proof = env.delegation();
        denied(&env.install(&patch.initial, &proof).await);
        let mut collision = request.clone();
        collision["correlation_id"] = json!(cancel_id);
        assert_eq!(
            error_code(&custody::send(&env, &collision, &patch).await),
            "conflict"
        );
        assert_eq!(custody::original(&env, &request, &patch), original);
        // A NEW root may use the same generation: cancellation advanced no
        // watermark. It cannot resurrect or rewrite either original ID.
        let fresh = custody::request(&mut env, &patch);
        applied(&custody::send(&env, &fresh, &patch).await);
        assert_eq!(custody::sql_receipt(&env, &id), terminal);
        assert_eq!(custody::audit(&env, &request, &patch, &terminal), audit);
        // Fresh disclosure still requires hub.cancel; the saved receipt is not
        // an evergreen authority. Original patch receipt stays independently readable.
        custody::db(&env)
            .execute(
                "DELETE FROM proto_scopes WHERE actor=?1 AND ticket=?2 AND method='hub.cancel'",
                rusqlite::params![env.actor, env.ticket],
            )
            .unwrap();
        assert_eq!(error_code(&env.call(cancel).await), "permission_denied");
        assert_eq!(
            error_code(&receipt_of(&mut env, &cancel_id).await),
            "not_found"
        );
        assert_eq!(result_of(&receipt_of(&mut env, &id).await), terminal);
    });
}
