use super::*;
use coglet_runtime::router_service::Composition;

#[test]
fn default_off_and_unprepared_owner_do_not_open_any_store() {
    assert!(
        Host::default()
            .local_collaborator_factory()
            .unwrap()
            .is_none()
    );
    let owner = Host::with_local_receivers(Vec::new(), Vec::new());
    assert_eq!(
        owner.local_collaborator_factory().err().unwrap(),
        "Work owner not configured"
    );
    assert!(
        owner
            .receivers
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .databases
            .is_some()
    );
    assert!(owner.prepared.lock().unwrap().is_none());
}

#[test]
fn refused_entry_configuration_preserves_unconsumed_inputs_and_no_store() {
    let root = tempfile::tempdir().unwrap();
    let owner = Host::with_local_receivers(Vec::new(), Vec::new());
    let settings = serde_json::json!({
        "root": root.path(), "identity_path": root.path().join("identity"),
        "listen": "127.0.0.1:9", "target": "fixture", "source": "fixture",
        "peering": {"links": []}
    });
    assert_eq!(
        owner.entry_authorities(&settings).err().unwrap(),
        "installed Work requires an existing sole Store and pinned peers"
    );
    assert!(!root.path().join("kernel.db").exists());
    assert!(owner.prepared.lock().unwrap().is_none());
    assert_eq!(
        owner.local_collaborator_factory().err().unwrap(),
        "Work owner not configured"
    );
    assert!(
        owner
            .receivers
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .databases
            .is_some()
    );
}

#[test]
fn existing_store_is_retained_by_original_factory_and_inputs_are_once_only() {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(Mutex::new(
        Store::open(root.path().join("original.db")).unwrap(),
    ));
    let original = Arc::downgrade(&store);
    let owner = Host::with_local_receivers(Vec::new(), Vec::new());
    let peer = iroh::SecretKey::generate().public();
    let settings: Settings = serde_json::from_value(serde_json::json!({
        "root": root.path(), "identity_path": root.path().join("identity"),
        "listen": "127.0.0.1:9", "target": "fixture", "source": "fixture",
        "peering": {"links": []}
    }))
    .unwrap();
    *owner.prepared.lock().unwrap() = Some(Prepared {
        settings,
        store: store.clone(),
        witness: Witness {
            hub: peer,
            device: peer,
            target: "fixture".into(),
            scope: coglet_proto::authority::Scope {
                actor: "fixture".into(),
                ticket: None,
            },
            grant: coglet_proto::authority::Grant {
                method: "manage.step".into(),
                target: Some("fixture".into()),
                expires: 1,
                generation: 1,
            },
            delegation_generation: 1,
        },
        peer,
    });
    let factory = owner.local_collaborator_factory().unwrap().unwrap();
    assert_eq!(
        Arc::strong_count(&store),
        3,
        "factory must retain the actual Store, not open a replacement"
    );
    assert_eq!(
        owner.local_collaborator_factory().err().unwrap(),
        "Work receiver inputs already consumed"
    );
    drop(owner);
    drop(store);
    assert!(original.upgrade().is_some());
    drop(factory);
    assert!(original.upgrade().is_none());
}
