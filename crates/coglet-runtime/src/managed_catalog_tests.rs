use super::*;
use crate::execution::ReceiptScope;

const RAW: &str = include_str!("../examples/trusted-extension-catalog.json");

fn pin(raw: Option<&str>) -> TargetPin {
    serde_json::from_value(json!({
        "grant_generation":1,"delegation_generation":1,
        "trusted_extension_catalog":raw.map(|raw| json!({"json":raw,"sha256":digest(raw.as_bytes())}))
    })).unwrap()
}

fn setup() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone()
}

#[test]
fn managed_catalog_valid_install_recovery_parity_and_default_denial() {
    for profile in [
        crate::ContractProfile::Surface01,
        crate::ContractProfile::Surface02,
    ] {
        let mut setup = setup();
        setup["contract_profile"] = serde_json::to_value(profile).unwrap();
        setup["initial_files"]
            .as_object_mut()
            .unwrap()
            .retain(|path, _| !path.starts_with("/data/"));
        let mut pin = pin(Some(RAW));
        pin.trusted_extension_catalog
            .as_mut()
            .unwrap()
            .contract_profile = profile;
        let dir = tempfile::tempdir().unwrap();
        let wal = dir.path().join("state.wal");
        let scope = ReceiptScope {
            actor: "local".into(),
            ticket: None,
            method: "hub.install".into(),
        };
        let identity = json!({"live_commit":"0".repeat(40)});
        let service = RuntimeService::open_for_install_with_catalog(
            &wal,
            &setup,
            8,
            pin.extension_catalog(&setup).unwrap(),
            (&identity, &"a".repeat(32), &scope),
            None,
            &|| Ok(1),
        )
        .unwrap();
        assert_eq!(service.managed_identity(), Some(&identity));
        drop(service);
        let before = std::fs::read(&wal).unwrap();
        {
            let store = DurableStore::open(&wal).unwrap();
            assert_eq!(
                store.state().unwrap()["catalog_pin"],
                digest(RAW.as_bytes())
            );
        }
        let service = RuntimeService::open_with_catalog_and_gateway_origin(
            &wal,
            &setup,
            8,
            pin.extension_catalog(&setup).unwrap(),
            None,
        )
        .unwrap();
        assert_eq!(service.managed_identity(), Some(&identity));
        drop(service);
        assert!(RuntimeService::open_with_gateway_origin(&wal, &setup, 8, None).is_err());
        // Whitespace changes have the same schema meaning but a different exact pin.
        let changed = format!("{RAW}\n");
        assert!(
            RuntimeService::open_with_catalog_and_gateway_origin(
                &wal,
                &setup,
                8,
                {
                    let mut changed_pin = self::pin(Some(&changed));
                    changed_pin
                        .trusted_extension_catalog
                        .as_mut()
                        .unwrap()
                        .contract_profile = profile;
                    changed_pin.extension_catalog(&setup).unwrap()
                },
                None,
            )
            .is_err()
        );
        assert_eq!(std::fs::read(&wal).unwrap(), before);
    }
}

fn pin_catalog(raw: &str, setup: &Value) -> crate::TrustedExtensionCatalog {
    pin(Some(raw)).extension_catalog(setup).unwrap()
}

#[test]
fn managed_catalog_wrong_pin_and_closed_record_refuse_before_wal() {
    let mut target = pin(Some(RAW));
    target.trusted_extension_catalog.as_mut().unwrap().sha256 = "0".repeat(64);
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("absent.wal");
    let result = target.extension_catalog(&setup()).and_then(|catalog| {
        RuntimeService::open_with_catalog_and_gateway_origin(&wal, &setup(), 8, catalog, None)
    });
    assert!(result.is_err());
    assert!(!wal.exists());
    assert!(serde_json::from_value::<TargetPin>(json!({"grant_generation":1,"delegation_generation":1,
        "trusted_extension_catalog":{"json":RAW,"sha256":digest(RAW.as_bytes()),"url":"https://invalid"}})).is_err());
    assert!(
        serde_json::from_value::<TargetPin>(
            json!({"grant_generation":1,"delegation_generation":1})
        )
        .unwrap()
        .trusted_extension_catalog
        .is_none()
    );
}

#[test]
fn managed_catalog_no_config_does_not_authorize_extension_actions() {
    let setup = setup();
    let absent = pin(None).extension_catalog(&setup).unwrap();
    assert!(absent.binding("game.move", "action").is_err());
    let allowed = pin_catalog(RAW, &setup);
    assert!(allowed.binding("game.move", "action").is_ok());
}

#[test]
fn managed_catalog_handler_wrong_pin_refuses_before_directories_or_service() {
    let dir = tempfile::tempdir().unwrap();
    let hub = iroh::SecretKey::from_bytes(&[11; 32]).public();
    let device = iroh::SecretKey::from_bytes(&[12; 32]).public();
    let mut target = pin(Some(RAW));
    target
        .trusted_extension_catalog
        .as_mut()
        .unwrap()
        .json
        .push(' ');
    let config = DeviceConfig {
        hub,
        device,
        wal_root: dir.path().join("wal"),
        quarantine: dir.path().join("quarantine"),
        catalog: json!([]),
        grants: json!({}),
        kill_switch: None,
        targets: BTreeMap::from([("test".into(), target)]),
        adapter: None,
        profile: None,
    };
    assert!(
        DeviceHandler::new(
            config,
            Authority::open(dir.path().join("authority.db")).unwrap(),
            dir.path().join("unused-validator"),
            Arc::new(|| Some(1))
        )
        .is_err()
    );
    assert!(!dir.path().join("wal").exists());
    assert!(!dir.path().join("quarantine").exists());
}
