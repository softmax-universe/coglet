//! Actual encrypted Session -> production receiver/executable admission -> original SQL.
//! Local Authority transitions + handler reopen, NOT daemon death, uninstall or key rotation.
use super::*;
use patch_receipt_custody as custody;

fn watermark(env: &Env) -> u64 {
    let db = custody::db(env);
    let mut query = db.prepare("SELECT generation FROM proto_patch_staging WHERE hub=?1 AND target=?2 UNION ALL SELECT generation FROM proto_patch_watermarks WHERE hub=?1 AND target=?2").unwrap();
    query
        .query_map(
            rusqlite::params![env.hub.id().to_string(), env.coglet],
            |r| r.get::<_, String>(0),
        )
        .unwrap()
        .map(|r| r.unwrap().parse::<u64>().unwrap())
        .max()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn generation_lifetime_real_receiver_retains_cas_across_local_authority_renewal() {
    timed!(async {
        let mut env = Env::new(0x95, Options::receipts()).await.unwrap();
        let initial = env.bundle(41, None, &[("generation-marker", b"original")]);
        let request = custody::request(&mut env, &initial);
        let id = request["correlation_id"].as_str().unwrap().to_owned();
        let reply = custody::send(&env, &request, &initial).await;
        applied(&reply);
        let terminal = custody::sql_receipt(&env, &id);
        let original = custody::original(&env, &request, &initial);
        let audit = custody::audit(&env, &request, &initial, &terminal);
        let staged = custody::db(&env)
            .query_row(
                "SELECT generation,revision,files,operation_id FROM proto_patch_staging",
                [],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(watermark(&env), 41);
        assert_eq!(
            result_of(&custody::send(&env, &request, &initial).await),
            terminal
        );
        for mode in 0..2 {
            env.retire_handler().await;
            let authority = Authority::open(env.root.join("authority.sqlite")).unwrap();
            if mode == 0 {
                authority
                    .revoke_delegation(env.hub.id(), &env.coglet)
                    .unwrap();
                assert!(
                    authority
                        .authorize_delegation(
                            env.hub.id(),
                            env.endpoint.id(),
                            &env.coglet,
                            "manage.patch",
                            || Some(T0),
                            DELEGATION_GEN
                        )
                        .is_err()
                );
                let signed = Env::delegation_for(
                    &env.coglet_key,
                    &env.coglet,
                    env.hub.id().to_string(),
                    env.endpoint.id().to_string(),
                    DELEGATION_GEN + 1,
                    DELEGATION_EXPIRES,
                    &env.delegation_methods,
                );
                authority
                    .replace_delegation(
                        env.hub.id(),
                        env.endpoint.id(),
                        &env.coglet,
                        &signed,
                        || Some(T0),
                    )
                    .unwrap();
                env.config
                    .targets
                    .get_mut(&env.coglet)
                    .unwrap()
                    .delegation_generation = DELEGATION_GEN + 1;
            } else {
                // This is actual peer revocation and local grant re-enrollment,
                // not an invented uninstall/reset/key-rotation API.
                authority.revoke_peer(env.hub.id()).unwrap();
                assert!(authority.enroll(env.hub.id(), None).is_err());
                authority.open_window(Duration::from_secs(30)).unwrap();
                let grants: Vec<_> = METHODS
                    .iter()
                    .map(|method| Grant {
                        method: (*method).into(),
                        target: Some(env.coglet.clone()),
                        expires: T0 + 100_000,
                        generation: GRANT_GEN + 1,
                    })
                    .collect();
                let invite = authority
                    .issue_invite(env.hub.id(), Duration::from_secs(30), grants.clone())
                    .unwrap();
                authority.enroll(env.hub.id(), Some(&invite)).unwrap();
                let scope = Scope {
                    actor: env.actor.clone(),
                    ticket: Some(env.ticket.clone()),
                };
                for grant in grants {
                    authority
                        .provision_scope(env.hub.id(), &scope, &grant)
                        .unwrap();
                }
                env.config
                    .targets
                    .get_mut(&env.coglet)
                    .unwrap()
                    .grant_generation = GRANT_GEN + 1;
            }
            drop(authority);
            env.reopen_handler(true).await;
            assert_eq!(watermark(&env), 41);
            // Renewed authority cannot borrow an old ID's frozen generation pins.
            denied(&custody::send(&env, &request, &initial).await);
            assert_eq!(error_code(&receipt_of(&mut env, &id).await), "not_found");
            for generation in [40, 41] {
                let stale = env.bundle(generation, None, &[("generation-marker", b"replay")]);
                let new_request = custody::request(&mut env, &stale);
                let refused = custody::send(&env, &new_request, &stale).await;
                assert_eq!(result_of(&refused)["state"], "failed", "{refused}");
                assert_eq!(
                    result_of(&refused)["error"]["code"],
                    "conflict",
                    "{refused}"
                );
                let failed =
                    custody::sql_receipt(&env, new_request["correlation_id"].as_str().unwrap());
                assert_eq!(failed["state"], "failed");
                assert_eq!(failed["error"]["code"], "conflict");
                assert_eq!(failed["error"]["message"], "generation");
            }
            assert_eq!(watermark(&env), 41);
            assert_eq!(
                custody::db(&env)
                    .query_row(
                        "SELECT generation,revision,files,operation_id FROM proto_patch_staging",
                        [],
                        |r| Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?
                        ))
                    )
                    .unwrap(),
                staged
            );
            assert_eq!(custody::original(&env, &request, &initial), original);
            assert_eq!(custody::sql_receipt(&env, &id), terminal);
            assert_eq!(custody::audit(&env, &request, &initial, &terminal), audit);
            custody::assert_no_private_state(&env);
        }
        // A strictly newer signed root is still permitted, under only NEW pins.
        let fresh = env.bundle(42, None, &[("generation-marker", b"renewed")]);
        let fresh_request = custody::request(&mut env, &fresh);
        applied(&custody::send(&env, &fresh_request, &fresh).await);
        let fresh_id = fresh_request["correlation_id"].as_str().unwrap();
        let fresh_receipt = custody::sql_receipt(&env, fresh_id);
        assert_eq!(watermark(&env), 42);
        env.restart_handler().await;
        assert_eq!(
            result_of(&custody::send(&env, &fresh_request, &fresh).await),
            fresh_receipt
        );
        assert_eq!(
            result_of(&receipt_of(&mut env, fresh_id).await),
            fresh_receipt
        );
        assert_eq!(watermark(&env), 42);
        assert_eq!(custody::original(&env, &request, &initial), original);
        assert_eq!(custody::audit(&env, &request, &initial, &terminal), audit);
        let status = env.simple("hub.status").await;
        assert!(status.get("error").is_none(), "{status}");
        assert_eq!(status["result"]["live_tree"], Value::Null);
        assert_eq!(status["result"]["generation"], Value::Null);
        custody::assert_no_private_state(&env);
        let delegation = Env::delegation_for(
            &env.coglet_key,
            &env.coglet,
            env.hub.id().to_string(),
            env.endpoint.id().to_string(),
            DELEGATION_GEN + 1,
            DELEGATION_EXPIRES,
            &env.delegation_methods,
        );
        applied(&env.install(&fresh.initial, &delegation).await);
        applied(&env.simple("hub.stop").await);
        env.restart_handler().await;
        let installed = env.simple("hub.status").await;
        assert_eq!(installed["result"]["live_tree"], fresh.tip);
        assert_eq!(installed["result"]["generation"], 42);
        // This is a real installed/stopped WAL, not a synthesized installed
        // result. Current-base replay must fail without replacing its files.
        let replay = env.bundle(
            42,
            Some(&fresh.tip),
            &[("generation-marker", b"replayed installed")],
        );
        let replay_request = custody::request(&mut env, &replay);
        let replayed = custody::send(&env, &replay_request, &replay).await;
        assert_eq!(result_of(&replayed)["state"], "failed");
        assert_eq!(result_of(&replayed)["error"]["code"], "conflict");
        let unchanged = env.simple("hub.status").await;
        assert_eq!(unchanged["result"]["live_tree"], fresh.tip);
        assert_eq!(unchanged["result"]["generation"], 42);
        let successor = env.bundle(
            43,
            Some(&fresh.tip),
            &[("generation-marker", b"new installed")],
        );
        let successor_request = custody::request(&mut env, &successor);
        applied(&custody::send(&env, &successor_request, &successor).await);
        env.restart_handler().await;
        let recovered = env.simple("hub.status").await;
        assert_eq!(recovered["result"]["live_tree"], successor.tip);
        assert_eq!(recovered["result"]["generation"], 43);
        assert_eq!(watermark(&env), 43);
        assert_eq!(custody::original(&env, &request, &initial), original);
        assert_eq!(custody::audit(&env, &request, &initial, &terminal), audit);
        env.retire_handler().await;
    });
}
