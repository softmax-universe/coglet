//! Signed artifact/WAL fixture proof, not a daemon or native guest qualification.
use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_required_operation_grant_denial_preserves_code_through_recovery() {
    use coglet_proto::manage_patch::PatchError;
    let f = Fixture::with_profile(ContractProfile::Surface02);
    let (history, _) = f.seed(true).await;
    let files = code_projection(&history["revisions"][1]["setup"]).unwrap();
    f.handler.verify_patch_code(&f.target, &files).unwrap();
    // Catalog availability is not authority: preserve its existing recovery
    // diagnostic/fallback rather than relabeling every admission failure.
    let mut absent_catalog = f.handler.config().clone();
    absent_catalog.catalog = json!([]);
    let unavailable = DeviceHandler::new(
        absent_catalog,
        f.handler.inner.authority.clone(),
        &f.handler.inner.validator,
        Arc::new(|| Some(10)),
    )
    .unwrap();
    assert_eq!(
        unavailable
            .verify_patch_code(&f.target, &files)
            .unwrap_err(),
        PatchError::Invalid("manifest_policy")
    );
    assert_eq!(
        unavailable
            .authenticate_code_history(&f.target, &history)
            .await
            .unwrap_err(),
        "manifest_policy"
    );
    // Withdraw only operation authority; retain identity, profile and catalog.
    let mut config = f.handler.config().clone();
    config.grants["operations"] = json!([]);
    let handler = DeviceHandler::new(
        config,
        f.handler.inner.authority.clone(),
        &f.handler.inner.validator,
        Arc::new(|| Some(10)),
    )
    .unwrap();
    assert_eq!(
        handler
            .admit_target_manifest(&f.target, &history["revisions"][1]["setup"])
            .unwrap_err(),
        "permission_denied"
    );
    assert_eq!(
        handler.verify_patch_code(&f.target, &files).unwrap_err(),
        PatchError::PermissionDenied("missing operation grant")
    );
    assert_eq!(
        handler
            .authenticate_code_history(&f.target, &history)
            .await
            .unwrap_err(),
        "permission_denied"
    );
    // A valid catalog with an unrecognized required operation stays invalid.
    let mut malformed = files.clone();
    let mut manifest: Value =
        serde_json::from_slice(&hex::decode(&files["manifest.json"]).unwrap()).unwrap();
    manifest["required_capabilities"] = json!(["unknown.operation"]);
    malformed.insert(
        "manifest.json".into(),
        hex::encode(serde_json::to_vec(&manifest).unwrap()),
    );
    assert_eq!(
        handler
            .verify_patch_code(&f.target, &malformed)
            .unwrap_err()
            .code(),
        "invalid_argument"
    );
    let mut bad_module = files.clone();
    bad_module.insert("bin/step.wasm".into(), "00".into());
    assert_eq!(
        handler
            .verify_patch_code(&f.target, &bad_module)
            .unwrap_err()
            .code(),
        "invalid_argument"
    );
}

#[test]
fn installed_profile_config_is_explicit_and_fail_closed() {
    let base = json!({"grant_generation":1,"delegation_generation":1});
    let pin: TargetPin = serde_json::from_value(base.clone()).unwrap();
    assert_eq!(pin.contract_profile, ContractProfile::Surface01);
    for (name, expected) in [
        ("surface-0.1", ContractProfile::Surface01),
        ("surface-0.2", ContractProfile::Surface02),
    ] {
        let mut value = base.clone();
        value["contract_profile"] = json!(name);
        assert_eq!(
            serde_json::from_value::<TargetPin>(value)
                .unwrap()
                .contract_profile,
            expected
        );
    }
    for bad in [Value::Null, json!("surface-0.3"), json!(true)] {
        let mut value = base.clone();
        value["contract_profile"] = bad;
        assert!(serde_json::from_value::<TargetPin>(value).is_err());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_profile_signed_history_reopens_and_refuses_both_rebindings() {
    for profile in [ContractProfile::Surface01, ContractProfile::Surface02] {
        let f = Fixture::with_profile(profile);
        let (history, _) = f.seed(true).await;
        let (_, setup, _) = f.handler.recover_setup(&f.target).await.unwrap().unwrap();
        assert_eq!(ContractProfile::from_setup(&setup).unwrap(), profile);
        for path in ["/root", "/revisions/0/setup", "/revisions/1/setup"] {
            let mut tampered = history.clone();
            tampered.pointer_mut(path).unwrap()["contract_profile"] =
                json!(if profile == ContractProfile::Surface01 {
                    ContractProfile::Surface02
                } else {
                    ContractProfile::Surface01
                });
            assert!(
                f.handler
                    .authenticate_code_history(&f.target, &tampered)
                    .await
                    .is_err()
            );
        }
        if profile == ContractProfile::Surface01 {
            assert!(setup.get("contract_profile").is_none());
        }
        let service = f.handler.share_service(&f.target).unwrap();
        let mut candidate = f.patch_revision(&service.lock().unwrap(), 9);
        candidate.setup["contract_profile"] = json!(if profile == ContractProfile::Surface01 {
            ContractProfile::Surface02
        } else {
            ContractProfile::Surface01
        });
        let before = std::fs::read(f.handler.wal(&f.target)).unwrap();
        assert!(
            service
                .lock()
                .unwrap()
                .apply_code_revision(&candidate, &|| Ok(10))
                .unwrap_err()
                .contains("profile")
        );
        assert_eq!(std::fs::read(f.handler.wal(&f.target)).unwrap(), before);
        drop(service);
        let mut config = f.handler.config().clone();
        let validator = f.handler.inner.validator.clone();
        let wal = f.handler.wal(&f.target);
        drop(f.handler);
        let handler = DeviceHandler::new(
            config.clone(),
            Authority::open(f.dir.path().join("authority.db")).unwrap(),
            &validator,
            Arc::new(|| Some(10)),
        )
        .unwrap();
        handler.recover_running().await.unwrap();
        handler.recover_setup(&f.target).await.unwrap().unwrap();
        assert_eq!(
            handler
                .share_service(&f.target)
                .unwrap()
                .lock()
                .unwrap()
                .managed_code_history()
                .unwrap(),
            history
        );
        assert_eq!(std::fs::read(&wal).unwrap(), before);
        drop(handler);
        config.targets.get_mut(&f.target).unwrap().contract_profile =
            if profile == ContractProfile::Surface01 {
                ContractProfile::Surface02
            } else {
                ContractProfile::Surface01
            };
        let wrong = DeviceHandler::new(
            config,
            Authority::open(f.dir.path().join("authority.db")).unwrap(),
            &validator,
            Arc::new(|| Some(10)),
        )
        .unwrap();
        assert!(
            wrong
                .recover_running()
                .await
                .unwrap_err()
                .contains("profile")
        );
        assert!(wrong.share_service(&f.target).is_none());
        assert_eq!(std::fs::read(&wal).unwrap(), before);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_profile_origin_must_match_before_recovery() {
    for profile in [ContractProfile::Surface01, ContractProfile::Surface02] {
        let f = Fixture::with_profile(profile);
        let mut config = f.handler.config().clone();
        let target = config.targets.get_mut(&f.target).unwrap();
        target.gateway_origin = Some(crate::GatewayOriginPin {
            contract_profile: if profile == ContractProfile::Surface01 {
                ContractProfile::Surface02
            } else {
                ContractProfile::Surface01
            },
            trace_id: "11".repeat(16),
            coglet: f.target.clone(),
            code_hash: "22".repeat(32),
            manifest_hash: "33".repeat(32),
            code_tree_hash: "44".repeat(32),
        });
        let result = DeviceHandler::new(
            config,
            f.handler.inner.authority.clone(),
            &f.handler.inner.validator,
            Arc::new(|| Some(10)),
        );
        assert!(result.err().unwrap().contains("contract profile mismatch"));
        assert!(!f.handler.wal(&f.target).exists());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_profile_cached_service_cannot_override_target() {
    for profile in [ContractProfile::Surface01, ContractProfile::Surface02] {
        let f = Fixture::with_profile(profile);
        let setup = setup_from_files(&f.files(1, true), &f.target, profile).unwrap();
        let other = if profile == ContractProfile::Surface01 {
            ContractProfile::Surface02
        } else {
            ContractProfile::Surface01
        };
        let mut wrong = setup.clone();
        wrong["contract_profile"] = json!(other);
        // Keep the fixture's operation legal under either grammar; the profile,
        // not incidental manifest syntax, must be the admission refusal.
        wrong["manifest"]["required_capabilities"] = json!([]);
        let path = f.dir.path().join("wrong-cache.wal");
        let service = RuntimeService::open(&path, &wrong, QUEUE).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        f.handler
            .inner
            .services
            .lock()
            .unwrap()
            .insert(f.target.clone(), Arc::new(Mutex::new(service)));
        assert!(
            f.handler
                .open_service(&f.target, &setup)
                .err()
                .unwrap()
                .contains("profile")
        );
        assert!(
            f.handler
                .original_setup(&f.target)
                .unwrap_err()
                .contains("profile")
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_profile_fresh_install_uses_setup_catalog_profile() {
    let f = Fixture::with_profile(ContractProfile::Surface02);
    let root = f.historical(1, None);
    let setup = f.handler.historical_code(&f.target, &root).await.unwrap();
    let path = f.handler.wal(&f.target);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let scope = ReceiptScope {
        actor: "local".into(),
        ticket: None,
        method: "hub.install".into(),
    };
    let identity = json!({"initial":root});
    let service = RuntimeService::open_for_install(
        &path,
        &setup,
        QUEUE,
        (&identity, &"01".repeat(16), &scope),
        None,
        &|| Ok(10),
    )
    .unwrap();
    assert_eq!(service.contract_profile(), ContractProfile::Surface02);
    assert!(service.managed_install_receipt().is_some());
    let bytes = std::fs::read(&path).unwrap();
    drop(service);
    f.handler.recover_running().await.unwrap();
    f.handler.recover_setup(&f.target).await.unwrap().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_profile_rejects_supplied_setup_before_publication() {
    for profile in [ContractProfile::Surface01, ContractProfile::Surface02] {
        let f = Fixture::with_profile(profile);
        let mut setup = setup_from_files(&f.files(1, true), &f.target, profile).unwrap();
        setup["contract_profile"] = json!(if profile == ContractProfile::Surface01 {
            ContractProfile::Surface02
        } else {
            ContractProfile::Surface01
        });
        assert!(
            f.handler
                .open_service(&f.target, &setup)
                .err()
                .unwrap()
                .contains("profile")
        );
        assert!(!f.handler.wal(&f.target).exists());
        assert!(f.handler.share_service(&f.target).is_none());
    }
}
