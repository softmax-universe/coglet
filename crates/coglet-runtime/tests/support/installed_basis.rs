//! Real signed manage.patch/iroh/DeviceHandler/WAL basis observations. These are
//! in-process embedding proofs, not cross-process local-interface or M3/R3 gates.
use super::*;

fn scope(env: &Env) -> Scope {
    Scope {
        actor: env.actor.clone(),
        ticket: Some(env.ticket.clone()),
    }
}

// Receiver admission is an observation, not a lease or native-world acceptance.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_manifest_binds_original_receiver_and_refuses_changed_basis() {
    let mut env = Env::new(199, Options::default()).await.unwrap();
    let a = env.bundle(1, None, &[("payload", b"original")]);
    assert_eq!(env.push(&a).await["result"]["state"], "applied");
    assert_eq!(
        env.install(&a.initial, &env.delegation()).await["result"]["state"],
        "applied"
    );
    let reader = scope(&env);
    let handler = env.handler.as_ref().unwrap();
    let basis = handler
        .installed_patch_basis(&env.coglet, &reader)
        .await
        .unwrap();
    let files = basis.files().clone();
    let admission = Arc::new(
        handler
            .admit_installed_patch(basis, files.clone())
            .await
            .unwrap(),
    );
    assert_eq!(admission.tree(), a.tip);
    assert_eq!(admission.files(), &files);
    admission.check_current_for_new_effect().await.unwrap();
    let observed = handler
        .installed_patch_basis(&env.coglet, &reader)
        .await
        .unwrap();
    assert!(admission.matches_observation(&observed, &files));
    let mut invalid = files.clone();
    invalid.insert("bin/step.wasm".into(), hex::encode(b"not wasm"));
    assert!(
        handler
            .admit_installed_patch(observed, invalid)
            .await
            .is_err()
    );
    let b = env.bundle(2, Some(&a.tip), &[("payload", b"successor")]);
    assert_eq!(env.push(&b).await["result"]["state"], "applied");
    assert!(admission.check_current_for_new_effect().await.is_err());
    // Same code after ABA does not refresh the original provenance.
    let back = env.bundle(3, Some(&b.tip), &[("payload", b"original")]);
    assert_eq!(back.tip, a.tip);
    assert_eq!(env.push(&back).await["result"]["state"], "applied");
    assert!(admission.check_current_for_new_effect().await.is_err());
    let handler = env.handler.as_ref().unwrap();
    let basis = handler
        .installed_patch_basis(&env.coglet, &reader)
        .await
        .unwrap();
    let current = Arc::new(
        handler
            .admit_installed_patch(basis, files.clone())
            .await
            .unwrap(),
    );
    current.check_current_for_new_effect().await.unwrap();
    let old = handler
        .installed_patch_basis(&env.coglet, &reader)
        .await
        .unwrap();
    env.restart_handler().await;
    let handler = env.handler.as_ref().unwrap();
    let reopened = handler
        .installed_patch_basis(&env.coglet, &reader)
        .await
        .unwrap();
    assert_eq!(reopened.files(), &files);
    assert!(
        !current.matches_observation(&reopened, &files),
        "replacement receiver is not the original witness"
    );
    assert!(current.check_current_for_new_effect().await.is_err());
    assert!(handler.admit_installed_patch(old, files).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_manifest_checks_guest_grants_abi_and_revoked_reader() {
    let mut env = Env::new(200, Options::default()).await.unwrap();
    env.config.catalog = json!([{"name":"expression.control","events":[],"reads":[],
        "actions":["expression.set_expression"],"exclusive":[],
        "schemas":{"expression.set_expression":"https://coglet.dev/spec/messages/expression.schema.json#/$defs/set-expression"}}]);
    env.restart_handler().await;
    let a = env.bundle(1, None, &[]);
    assert_eq!(env.push(&a).await["result"]["state"], "applied");
    assert_eq!(
        env.install(&a.initial, &env.delegation()).await["result"]["state"],
        "applied"
    );
    let handler = env.handler.as_ref().unwrap();
    let reader = scope(&env);
    let basis = handler
        .installed_patch_basis(&env.coglet, &reader)
        .await
        .unwrap();
    let files = basis.files().clone();
    let db = rusqlite::Connection::open(env.root.join("authority.sqlite")).unwrap();
    let custody = || {
        db.query_row("SELECT (SELECT count(*) FROM proto_patch_operations), (SELECT count(*) FROM proto_patch_audit)", [], |r| Ok((r.get::<_,i64>(0)?, r.get::<_,i64>(1)?))).unwrap()
    };
    let before = custody();
    let mut missing_grant = files.clone();
    let mut manifest: Value =
        serde_json::from_slice(&hex::decode(&files["manifest.json"]).unwrap()).unwrap();
    manifest["required_capabilities"] = json!(["expression.set_expression"]);
    missing_grant.insert(
        "manifest.json".into(),
        hex::encode(serde_json::to_vec(&manifest).unwrap()),
    );
    coglet_proto::manage_code::validate_code(&missing_grant, coglet_runtime::MAX_CODE_BYTES)
        .unwrap();
    assert_eq!(
        handler
            .admit_installed_patch(basis, missing_grant)
            .await
            .unwrap_err(),
        "permission_denied"
    );
    let basis = handler
        .installed_patch_basis(&env.coglet, &reader)
        .await
        .unwrap();
    let mut missing_abi = files.clone();
    let wasm = wat::parse_str("(module (memory (export \"memory\") 1 2))").unwrap();
    missing_abi.insert("bin/step.wasm".into(), hex::encode(&wasm));
    let mut provenance =
        coglet_proto::wire::decode(&hex::decode(&files["build/provenance.cbor"]).unwrap()).unwrap();
    provenance["rewritten_sha256"] = json!(hex::encode(Sha256::digest(&wasm)));
    missing_abi.insert(
        "build/provenance.cbor".into(),
        hex::encode(coglet_proto::wire::encode(&provenance).unwrap()),
    );
    coglet_proto::manage_code::validate_code(&missing_abi, coglet_runtime::MAX_CODE_BYTES).unwrap();
    assert_eq!(
        handler
            .admit_installed_patch(basis, missing_abi)
            .await
            .unwrap_err(),
        "invalid_argument"
    );
    assert_eq!(
        custody(),
        before,
        "admission cannot stage, reserve or audit a patch"
    );
    let basis = handler
        .installed_patch_basis(&env.coglet, &reader)
        .await
        .unwrap();
    let admission = Arc::new(handler.admit_installed_patch(basis, files).await.unwrap());
    admission.check_current_for_new_effect().await.unwrap();
    Authority::open(env.root.join("authority.sqlite"))
        .unwrap()
        .revoke_peer(env.hub.id())
        .unwrap();
    assert!(admission.check_current_for_new_effect().await.is_err());
    assert_eq!(custody(), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_basis_tracks_live_aba_not_preinstall_staging_and_reopens() {
    let mut env = Env::new(196, Options::default()).await.unwrap();
    let payload_a = vec![b'A'; 80_000];
    let payload_b = vec![b'B'; 80_000];
    let a = env.bundle(1, None, &[("payload", &payload_a)]);
    let staged = env.push(&a).await;
    assert_eq!(staged["result"]["state"], "applied", "{staged}");
    let reader = scope(&env);
    assert!(
        env.handler
            .as_ref()
            .unwrap()
            .installed_patch_basis(&env.coglet, &reader)
            .await
            .is_err()
    );
    let install = env.install(&a.initial, &env.delegation()).await;
    assert_eq!(install["result"]["state"], "applied", "{install}");
    let first = env
        .handler
        .as_ref()
        .unwrap()
        .installed_patch_basis(&env.coglet, &reader)
        .await
        .unwrap();
    assert_eq!(first.tree(), a.tip);
    assert_eq!(first.applied_generation(), 1);
    assert_eq!(first.receiver_high_water(), 1);
    assert_eq!(
        first.applied()["code"]["operation_id"],
        staged["result"]["operation_id"]
    );
    assert_eq!(
        first.applied()["initial"]["install"]["operation_id"],
        install["result"]["operation_id"]
    );
    assert_eq!(first.router(), env.hub.id().to_string());
    assert_eq!(first.device(), env.endpoint.id().to_string());
    assert_eq!(first.target(), env.coglet);
    assert_eq!(first.reader().actor, reader.actor);
    assert_eq!(first.reader().ticket, reader.ticket);
    assert_eq!(
        (first.grant_generation(), first.delegation_generation()),
        (GRANT_GEN, DELEGATION_GEN)
    );
    let b = env.bundle(2, Some(&a.tip), &[("payload", &payload_b)]);
    let changed = env.push(&b).await;
    assert_eq!(changed["result"]["state"], "applied", "{changed}");
    let second = env
        .handler
        .as_ref()
        .unwrap()
        .installed_patch_basis(&env.coglet, &reader)
        .await
        .unwrap();
    assert_eq!(second.tree(), b.tip);
    assert_eq!(second.files()["payload"], hex::encode(&payload_b));
    assert_eq!(second.generation_floor(), 2);
    // The preinstall row deliberately remains A, even after installed B.
    let authority = Authority::open(env.root.join("authority.sqlite")).unwrap();
    let patches = coglet_proto::authority::patches::PatchStore::new(authority).unwrap();
    assert_eq!(
        patches
            .staged(&env.hub.id(), &env.coglet)
            .unwrap()
            .unwrap()
            .revision(),
        a.tip
    );
    let back = env.bundle(3, Some(&b.tip), &[("payload", &payload_a)]);
    assert_eq!(back.tip, a.tip);
    let changed_back = env.push(&back).await;
    assert_eq!(changed_back["result"]["state"], "applied", "{changed_back}");
    let third = env
        .handler
        .as_ref()
        .unwrap()
        .installed_patch_basis(&env.coglet, &reader)
        .await
        .unwrap();
    assert_eq!(third.tree(), first.tree());
    assert_eq!(third.files(), first.files());
    assert_eq!(
        (third.applied_generation(), third.receiver_high_water()),
        (3, 3)
    );
    assert_ne!(third.applied(), first.applied());
    assert_eq!(
        third.applied()["code"]["operation_id"],
        changed_back["result"]["operation_id"]
    );
    let journal_before = env
        .handler
        .as_ref()
        .unwrap()
        .share_service(&env.coglet)
        .unwrap()
        .lock()
        .unwrap()
        .records()
        .len();
    env.restart_handler().await;
    let reopened = env
        .handler
        .as_ref()
        .unwrap()
        .installed_patch_basis(&env.coglet, &reader)
        .await
        .unwrap();
    assert_eq!(reopened.applied(), third.applied());
    assert_eq!(reopened.files(), third.files());
    assert_eq!(reopened.receiver_high_water(), 3);
    assert_eq!(
        env.handler
            .as_ref()
            .unwrap()
            .share_service(&env.coglet)
            .unwrap()
            .lock()
            .unwrap()
            .records()
            .len(),
        journal_before
    );
    // A captured basis is not a lease. Existing receiving base CAS refuses it.
    let stale = env.bundle(4, Some(second.tree()), &[("payload", b"C")]);
    let refused = env.push(&stale).await;
    assert_eq!(refused["result"]["state"], "failed", "{refused}");
    assert_eq!(refused["result"]["error"]["code"], "conflict");
    let after = env
        .handler
        .as_ref()
        .unwrap()
        .installed_patch_basis(&env.coglet, &reader)
        .await
        .unwrap();
    assert_eq!(after.receiver_high_water(), 3);
    assert_eq!(after.applied(), third.applied());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_basis_refuses_wrong_scope_revocation_and_clock_expiry() {
    let mut env = Env::new(197, Options::default()).await.unwrap();
    let a = env.bundle(1, None, &[]);
    assert_eq!(env.push(&a).await["result"]["state"], "applied");
    assert_eq!(
        env.install(&a.initial, &env.delegation()).await["result"]["state"],
        "applied"
    );
    let handler = env.handler.as_ref().unwrap();
    for reader in [
        Scope {
            actor: env.other_actor.clone(),
            ticket: Some(env.ticket.clone()),
        },
        Scope {
            actor: env.actor.clone(),
            ticket: None,
        },
        Scope {
            actor: env.actor.clone(),
            ticket: Some(OTHER_TICKET.into()),
        },
    ] {
        assert!(
            handler
                .installed_patch_basis(&env.coglet, &reader)
                .await
                .is_err()
        );
    }
    let reader = scope(&env);
    assert!(
        handler
            .installed_patch_basis(&env.coglet, &reader)
            .await
            .is_ok()
    );
    env.clock.store(DELEGATION_EXPIRES, Ordering::SeqCst);
    assert!(
        handler
            .installed_patch_basis(&env.coglet, &reader)
            .await
            .is_err()
    );
    env.clock.store(T0, Ordering::SeqCst);
    let authority = Authority::open(env.root.join("authority.sqlite")).unwrap();
    authority.revoke_peer(env.hub.id()).unwrap();
    assert!(
        handler
            .installed_patch_basis(&env.coglet, &reader)
            .await
            .is_err()
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_basis_refuses_wal_cut_until_original_sql_receipt_reconciles() {
    let mut env = Env::new(198, Options::default()).await.unwrap();
    let a = env.bundle(1, None, &[]);
    assert_eq!(env.push(&a).await["result"]["state"], "applied");
    assert_eq!(
        env.install(&a.initial, &env.delegation()).await["result"]["state"],
        "applied"
    );
    let reader = scope(&env);
    let before = env
        .handler
        .as_ref()
        .unwrap()
        .installed_patch_basis(&env.coglet, &reader)
        .await
        .unwrap();
    let db = rusqlite::Connection::open(env.root.join("authority.sqlite")).unwrap();
    let id = correlation(env.seq + 1);
    db.execute_batch(&format!("CREATE TRIGGER interrupt_basis_mirror BEFORE UPDATE OF receipt ON proto_patch_operations WHEN NEW.operation_id='{id}' BEGIN SELECT RAISE(ABORT,'basis mirror interruption'); END;")).unwrap();
    let b = env.bundle(2, Some(&a.tip), &[("payload", b"B")]);
    let uncertain = env.push(&b).await;
    assert_eq!(uncertain["error"]["code"], "unavailable", "{uncertain}");
    assert_eq!(db.query_row("SELECT json_extract(receipt,'$.state') FROM proto_patch_operations WHERE operation_id=?1", [&id], |r| r.get::<_,String>(0)).unwrap(), "queued");
    // The WAL has already cut B, but SQL original-operation custody is unresolved.
    assert_eq!(
        env.handler
            .as_ref()
            .unwrap()
            .share_service(&env.coglet)
            .unwrap()
            .lock()
            .unwrap()
            .managed_status()["generation"],
        2
    );
    assert_eq!(
        env.handler
            .as_ref()
            .unwrap()
            .installed_patch_basis(&env.coglet, &reader)
            .await
            .unwrap_err(),
        "conflict"
    );
    db.execute_batch("DROP TRIGGER interrupt_basis_mirror;")
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let state: String = db.query_row("SELECT json_extract(receipt,'$.state') FROM proto_patch_operations WHERE operation_id=?1", [&id], |r| r.get(0)).unwrap();
            if state == "applied" { break; }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.expect("ordinary receiver recovers original SQL mirror");
    let after = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match env
                .handler
                .as_ref()
                .unwrap()
                .installed_patch_basis(&env.coglet, &reader)
                .await
            {
                Ok(basis) => break basis,
                Err(e) if e == "conflict" => tokio::task::yield_now().await,
                Err(e) => panic!("basis recovery failed: {e}"),
            }
        }
    })
    .await
    .expect("receiver releases the conservative code fence");
    assert_eq!(after.applied()["code"]["operation_id"], id);
    assert_eq!(
        (after.applied_generation(), after.receiver_high_water()),
        (2, 2)
    );
    assert_ne!(after.applied(), before.applied());
    assert_eq!(after.tree(), b.tip);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM proto_patch_audit WHERE operation_id=?1",
            [&id],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}
