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
    let dir = tempfile::tempdir().unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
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
        DeviceHandler::new_with_entry_authorities(
            config(),
            Authority::open(dir.path().join("authority.sqlite")).unwrap(),
            dir.path().join("unused-validator"),
            Arc::new(|| Some(100)),
            Vec::new(),
            BTreeMap::from([(selected, provider.clone())]),
        )
    };
    assert!(construct(format!("coglet:{}", "ee".repeat(32))).is_err());
    for _ in 0..2 {
        let handler = construct(target.clone()).unwrap();
        let first = handler.open_service(&target, setup).unwrap();
        let second = handler.open_service(&target, setup).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        let locked = first.lock().unwrap();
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
        drop(locked);
        // Retire every service owner before the next original-WAL reopen.
        drop(first);
        drop(second);
        drop(handler);
    }
}
