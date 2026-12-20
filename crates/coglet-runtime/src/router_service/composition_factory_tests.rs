use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

struct Owner {
    prepared: AtomicBool,
    selected: AtomicUsize,
    factory: Option<Arc<dyn LocalCollaboratorFactory>>,
    fail: bool,
}
impl Composition for Owner {
    fn entry_authorities(
        &self,
        _: &Value,
    ) -> Result<BTreeMap<String, Arc<dyn crate::RuntimeEntryAuthority>>, String> {
        self.prepared.store(true, Ordering::SeqCst);
        Ok(BTreeMap::new())
    }
    fn local_collaborator_factory(
        &self,
    ) -> Result<Option<Arc<dyn LocalCollaboratorFactory>>, String> {
        assert!(self.prepared.load(Ordering::SeqCst));
        self.selected.fetch_add(1, Ordering::SeqCst);
        if self.fail {
            return Err("owner refusal".into());
        }
        Ok(self.factory.clone())
    }
    fn run(
        &self,
        _: DeviceHandler,
        _: tokio::sync::oneshot::Receiver<()>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + '_>> {
        panic!("must not start peer service")
    }
}
struct Refusal(AtomicUsize);
impl LocalCollaboratorFactory for Refusal {
    fn prepare(
        &self,
        config: &DeviceConfig,
        _: &Authority,
    ) -> Result<ReceiverCollaborators, String> {
        assert!(
            !config.wal_root.exists(),
            "factory must precede receiver recovery"
        );
        self.0.fetch_add(1, Ordering::SeqCst);
        Err("factory refusal".into())
    }
}
#[test]
fn sole_owner_factory_runs_after_store_preparation_before_recovery() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let key = SecretKey::generate();
    let identity = root.path().join("identity");
    fs::write(&identity, key.to_bytes()).unwrap();
    fs::set_permissions(&identity, fs::Permissions::from_mode(0o600)).unwrap();
    let wal = root.path().join("unopened-wal");
    let path = root.path().join("router.json");
    let config = json!({"hub": SecretKey::generate().public().to_string(),
        "device":key.public().to_string(),"identity_path":identity,
        "authority_path":root.path().join("authority.sqlite"),
        "validator_path":root.path().join("unused-validator"),"wal_root":wal,
        "quarantine":root.path().join("quarantine"),"catalog":{},"grants":{},
        "hub_addr":"127.0.0.1:9","targets":{},"work_executor":{}});
    fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
    for fail in [true, false] {
        let factory = Arc::new(Refusal(AtomicUsize::new(0)));
        let owner = Arc::new(Owner {
            prepared: AtomicBool::new(false),
            selected: AtomicUsize::new(0),
            factory: Some(factory.clone()),
            fail,
        });
        let error = run_with_composition(path.to_str().unwrap(), Some(owner.clone())).unwrap_err();
        assert_eq!(owner.selected.load(Ordering::SeqCst), 1);
        if fail {
            assert_eq!(error, "owner refusal");
            assert_eq!(factory.0.load(Ordering::SeqCst), 0);
        } else {
            #[cfg(feature = "native-engine")]
            {
                assert_eq!(error, "factory refusal");
                assert_eq!(factory.0.load(Ordering::SeqCst), 1);
            }
            #[cfg(not(feature = "native-engine"))]
            {
                assert_eq!(error, "installed Work requires native-engine");
                assert_eq!(factory.0.load(Ordering::SeqCst), 0);
            }
        }
        assert!(!wal.exists());
    }
}
#[test]
fn factory_selection_preserves_explicit_identity_and_refuses_two_owners() {
    let factory: Arc<dyn LocalCollaboratorFactory> = Arc::new(Refusal(AtomicUsize::new(0)));
    let owner = Owner {
        prepared: AtomicBool::new(true),
        selected: AtomicUsize::new(0),
        factory: Some(factory.clone()),
        fail: false,
    };
    assert!(local::select_factory(Some(&owner), Some(factory.clone())).is_err());
    let selected = local::select_factory(Some(&owner), None).unwrap().unwrap();
    assert!(Arc::ptr_eq(&factory, &selected));
    let selected = local::select_factory(None, Some(factory.clone()))
        .unwrap()
        .unwrap();
    assert!(Arc::ptr_eq(&factory, &selected));
    assert!(local::select_factory(None, None).unwrap().is_none());
}
