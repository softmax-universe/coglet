#[cfg(all(feature = "device", feature = "private-ownership-foundation"))]
mod local_factory_tests {
    use super::*;
    use coglet_proto::authority::Authority;
    use coglet_runtime::router_service::{
        LocalCollaboratorFactory, OriginalDatabase, OriginalDatabaseFactory,
    };
    use coglet_runtime::{
        DeviceConfig, ReceiverPublicationApply, ReceiverPublicationAuthority,
        ReceiverPublicationRequest,
    };

    struct Deny;
    impl ReceiverPublicationAuthority for Deny {
        fn with_current(
            &self,
            _: &ReceiverPublicationRequest<'_>,
            _: &mut ReceiverPublicationApply<'_>,
        ) -> Result<(), String> {
            Err("permission_denied".into())
        }
    }
    fn input(f: &Fx) -> OriginalDatabase {
        let db = f.db();
        OriginalDatabase {
            root: f.root.path().canonicalize().unwrap(),
            setup: f.setup.clone(),
            code: f.code.clone(),
            pins: database_fixture::pins(&db, &f.cat, digest(&f.code)),
            catalog: catalog(),
        }
    }
    fn config(f: &Fx) -> DeviceConfig {
        let key = iroh::SecretKey::generate().public();
        DeviceConfig {
            hub: key,
            device: key,
            wal_root: f.root.path().join("receiver"),
            quarantine: f.root.path().join("quarantine"),
            catalog: json!({}),
            grants: json!({}),
            kill_switch: None,
            adapter: None,
            profile: None,
            targets: [(
                C.into(),
                serde_json::from_value(json!({
                    "grant_generation":1,"delegation_generation":1,
                    "native_schedule":{"runtime_bytes":8388608,"stack_bytes":65536}
                }))
                .unwrap(),
            )]
            .into(),
        }
    }
    fn initialized() -> (Fx, DeviceConfig, Authority) {
        let f = Fx::new(wasm(&plan()), coglet_engine_wamr::COMPUTE_MODE);
        drop(f.service());
        let config = config(&f);
        std::fs::create_dir(&config.wal_root).unwrap();
        std::fs::rename(&f.wal, config.wal_root.join(digest(C.as_bytes()))).unwrap();
        let authority = Authority::open(&f.root.path().join("authority")).unwrap();
        (f, config, authority)
    }
    fn factory(inputs: Vec<OriginalDatabase>) -> OriginalDatabaseFactory {
        OriginalDatabaseFactory::new(inputs, Arc::new(Deny)).unwrap()
    }
    #[test]
    fn original_factory_reopens_pair_and_releases_wal_without_grant_or_execution() {
        let (f, config, authority) = initialized();
        let wal = config.wal_root.join(digest(C.as_bytes()));
        let before = std::fs::read(&wal).unwrap();
        let db_before = std::fs::read(&f.db_path).unwrap();
        let publication: Arc<dyn ReceiverPublicationAuthority> = Arc::new(Deny);
        let factory = OriginalDatabaseFactory::new(vec![input(&f)], publication.clone()).unwrap();
        let collaborators = factory.prepare(&config, &authority).unwrap();
        assert_eq!(collaborators.databases.len(), 1);
        assert!(Arc::ptr_eq(
            collaborators.publication.as_ref().unwrap(),
            &publication
        ));
        assert_eq!(before, std::fs::read(&wal).unwrap());
        assert_eq!(db_before, std::fs::read(&f.db_path).unwrap());
        // Stock recovery can acquire the original WAL after prepare, not a copy.
        drop(RuntimeService::open_completed(&wal, &f.setup, 1).unwrap());
        assert!(factory.prepare(&config, &authority).is_err());
        drop(collaborators);
    }
    #[test]
    fn original_factory_never_creates_missing_originals() {
        for missing in ["wal", "db"] {
            let (f, config, authority) = initialized();
            let factory = factory(vec![input(&f)]);
            let path = if missing == "wal" {
                config.wal_root.join(digest(C.as_bytes()))
            } else {
                f.db_path.clone()
            };
            std::fs::remove_file(&path).unwrap();
            assert!(factory.prepare(&config, &authority).is_err(), "{missing}");
            assert!(!path.exists(), "{missing} must not be bootstrapped");
            assert!(factory.prepare(&config, &authority).is_err());
        }
    }
    #[test]
    fn original_factory_refuses_duplicate_unselected_and_mismatched_code() {
        let (f, mut config, authority) = initialized();
        assert!(OriginalDatabaseFactory::new(vec![input(&f), input(&f)], Arc::new(Deny)).is_err());
        let mut wrong = input(&f);
        wrong.code.push(0);
        assert!(factory(vec![wrong]).prepare(&config, &authority).is_err());
        config.targets.clear();
        assert!(
            factory(vec![input(&f)])
                .prepare(&config, &authority)
                .is_err()
        );
    }
    #[test]
    fn original_factory_empty_selection_does_not_touch_wal_root() {
        let (f, mut config, authority) = initialized();
        config.wal_root = f.root.path().join("absent");
        assert!(
            factory(vec![])
                .prepare(&config, &authority)
                .unwrap()
                .databases
                .is_empty()
        );
        assert!(!config.wal_root.exists());
        assert!(
            coglet_runtime::router_service::ReceiverCollaborators::default()
                .publication
                .is_none()
        );
    }
}
