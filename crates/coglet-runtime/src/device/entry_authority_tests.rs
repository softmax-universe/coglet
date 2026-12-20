//! Startup composition seam only; this is not signed-installed/live Work proof.
use super::*;
struct Deny;
impl crate::RuntimeEntryAuthority for Deny {
    fn with_current(&self, _: &str, _: &mut crate::RuntimeEntryApply<'_>) -> Result<()> {
        Err("test authority refused".into())
    }
}
#[tokio::test]
async fn installed_provider_precedes_service_publication_and_survives_reopen() {
    provider_scenario(false, true).await;
}

#[tokio::test]
async fn trusted_local_receiver_preserves_work_provider_and_original_wal_reopen() {
    provider_scenario(true, true).await;
}

#[tokio::test]
async fn trusted_local_receiver_empty_collaborators_leave_database_and_work_default_off() {
    provider_scenario(true, false).await;
}

async fn provider_scenario(trusted_local: bool, with_provider: bool) {
    let dir = tempfile::tempdir().unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let setup = &cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"];
    let target = setup["manifest"]["id"].as_str().unwrap().to_owned();
    let config = || DeviceConfig {
        hub: iroh::SecretKey::from_bytes(&[71; 32]).public(),
        device: iroh::SecretKey::from_bytes(&[72; 32]).public(),
        wal_root: dir.path().join("wal"),
        quarantine: dir.path().join("quarantine"),
        catalog: json!([]),
        grants: json!({"coglet":target,"operations":[],"resources":[]}),
        kill_switch: None,
        targets: BTreeMap::from([(
            target.clone(),
            serde_json::from_value(json!({"grant_generation":7,"delegation_generation":9}))
                .unwrap(),
        )]),
        adapter: None,
        profile: None,
    };
    let provider: Arc<dyn crate::RuntimeEntryAuthority> = Arc::new(Deny);
    let construct = |selected: String| {
        let providers = if with_provider {
            BTreeMap::from([(selected, provider.clone())])
        } else {
            BTreeMap::new()
        };
        if trusted_local {
            return DeviceHandler::new_with_receiver_collaborators(
                config(),
                Authority::open(dir.path().join("authority.sqlite")).unwrap(),
                dir.path().join("unused-validator"),
                Arc::new(|| Some(100)),
                Vec::new(),
                providers,
                crate::router_service::ReceiverCollaborators::default(),
            );
        }
        DeviceHandler::new_with_entry_authorities(
            config(),
            Authority::open(dir.path().join("authority.sqlite")).unwrap(),
            dir.path().join("unused-validator"),
            Arc::new(|| Some(100)),
            Vec::new(),
            providers,
        )
    };
    if with_provider {
        assert!(construct(format!("coglet:{}", "ee".repeat(32))).is_err());
    }
    for _ in 0..2 {
        let handler = construct(target.clone()).unwrap();
        if !with_provider {
            // ABI 1.1 alone never selects a local Database/Catalog, even through
            // the opt-in constructor with an empty collaborator set.
            let mut database_manifest = setup["manifest"].clone();
            database_manifest["version"] = json!("1.1");
            database_manifest["database"] = json!({
                "schema_min": 1, "schema_max": 1, "catalog_hash": "0".repeat(64)
            });
            assert!(
                handler
                    .admit_configured_manifest(&target, &database_manifest)
                    .unwrap_err()
                    .to_string()
                    .contains("authenticated Database/Catalog")
            );
        }
        let first = handler.open_service(&target, setup).unwrap();
        let second = handler.open_service(&target, setup).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        let locked = first.lock().unwrap();
        if with_provider {
            assert!(Arc::ptr_eq(
                locked.entry_authority.as_ref().unwrap(),
                &provider
            ));
            assert_eq!(
                locked
                    .entry_authority
                    .as_ref()
                    .unwrap()
                    .with_current(&target, &mut |_| panic!("denied provider entered WAL"))
                    .unwrap_err(),
                "test authority refused"
            );
        } else {
            assert!(locked.entry_authority.is_none());
        }
        drop(locked);
        // Retire every service owner before the next original-WAL reopen.
        drop(first);
        drop(second);
        drop(handler);
    }
}
