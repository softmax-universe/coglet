use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Refuse {
    calls: AtomicUsize,
    expected_wal: PathBuf,
}
impl LocalCollaboratorFactory for Refuse {
    fn prepare(
        &self,
        config: &DeviceConfig,
        _: &Authority,
    ) -> Result<ReceiverCollaborators, String> {
        assert_eq!(config.wal_root, self.expected_wal);
        assert!(
            !config.wal_root.exists(),
            "factory must precede WAL recovery"
        );
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err("synthetic local admission refused".into())
    }
}

#[test]
fn trusted_local_factory_refusal_precedes_recovery_and_network() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let key = SecretKey::generate();
    let identity = root.path().join("identity");
    fs::write(&identity, key.to_bytes()).unwrap();
    fs::set_permissions(&identity, fs::Permissions::from_mode(0o600)).unwrap();
    let wal = root.path().join("unopened-wal");
    let factory = Arc::new(Refuse {
        calls: AtomicUsize::new(0),
        expected_wal: wal.clone(),
    });
    let mut config = json!({
        "hub": SecretKey::generate().public().to_string(),
        "device": key.public().to_string(), "identity_path": identity,
        "authority_path": root.path().join("authority.sqlite"),
        "validator_path": root.path().join("unused-validator"),
        "wal_root": wal, "quarantine": root.path().join("quarantine"),
        "catalog": {}, "grants": {}, "hub_addr": "127.0.0.1:9", "targets": {}
    });
    let path = root.path().join("router.json");
    fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
    let result = run_with_local_factory(path.to_str().unwrap(), None, factory.clone());
    #[cfg(feature = "native-engine")]
    {
        assert_eq!(result.unwrap_err(), "synthetic local admission refused");
        assert_eq!(factory.calls.load(Ordering::SeqCst), 1);
    }
    #[cfg(not(feature = "native-engine"))]
    {
        assert_eq!(result.unwrap_err(), "installed Work requires native-engine");
        assert_eq!(factory.calls.load(Ordering::SeqCst), 0);
    }
    assert!(!wal.exists());
    // No serialized field is allowed to acquire this trusted-local capability.
    for field in [
        "local_factory",
        "receiver_collaborators",
        "databases",
        "publication",
    ] {
        config[field] = json!({});
        fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
        assert!(
            run(path.to_str().unwrap())
                .unwrap_err()
                .contains("unknown field")
        );
        config.as_object_mut().unwrap().remove(field);
    }
    assert!(!wal.exists());
}
