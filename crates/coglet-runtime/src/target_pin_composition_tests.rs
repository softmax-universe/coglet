//! Bounded synthetic library proof, not installed daemon or product-media acceptance.
//! Installation uses the existing trusted fixture seam; owner provisioning and
//! shared-service attachment below use the public DeviceHandler API.
//!
//! Requirement map: closed_config_and_individual_identity covers independent
//! digests, disjoint namespaces, collision refusal, closed/mixed configuration,
//! default profile and legacy single-artifact identity. public_owner_session_and_original_wal
//! covers public owner admission, both catalogs on one shared session/service,
//! exact source/manifest owner, actor revoke, composite reopen and catalog/profile
//! refusal before original-WAL mutation. These synthetic schemas are not the
//! product's media payload contracts, and no guest/DB/provider executes here.
use super::*;
#[cfg(feature = "private-ownership-foundation")]
use crate::{SurfaceBinding, SurfaceSession, cbor};

fn artifacts() -> (String, String) {
    let private = json!({"version":1,"namespace":"media","entries":{"media.store":[]},
        "schemas":{"https://example.invalid/media#intent":"intent","https://example.invalid/media#snapshot":"snapshot"},
        "operations":{
            "media.intent":{"entry":"media.store","direction":"event","input":"https://example.invalid/media#intent","resources":[],"single_owner":true},
            "media.snapshot":{"entry":"media.store","direction":"event","input":"https://example.invalid/media#snapshot","resources":[],"single_owner":true}},
        "rules":{
            "intent":{"op":"record","fields":[{"name":"service","optional":false,"type":{"op":"primitive","name":"tstr"}}]},
            "snapshot":{"op":"record","fields":[{"name":"state","optional":false,"type":{"op":"primitive","name":"tstr"}}]}}});
    let public = json!({"version":1,"namespace":"babybear","entries":{"babybear.media":[]},
        "schemas":{"https://example.invalid/babybear#play":"play","https://example.invalid/babybear#result":"result"},
        "operations":{"babybear.play":{"entry":"babybear.media","direction":"action","input":"https://example.invalid/babybear#play","output":"https://example.invalid/babybear#result","resources":[],"single_owner":true}},
        "rules":{"play":{"op":"record","fields":[]},"result":{"op":"record","fields":[]}}});
    (private.to_string(), public.to_string())
}

fn target(private: &str, public: &str) -> TargetPin {
    serde_json::from_value(json!({"grant_generation":1,"delegation_generation":1,
        "trusted_extension_catalog":{"json":private,"sha256":digest(private.as_bytes()),
            "additional":[{"json":public,"sha256":digest(public.as_bytes())}]}}))
    .unwrap()
}

#[test]
fn target_pin_composition_closed_config_and_individual_identity() {
    let (private, public) = artifacts();
    let configured = target(&private, &public);
    let catalog = configured.extension_catalog().unwrap();
    assert_eq!(
        catalog.operation_pin("media.intent"),
        Some(digest(private.as_bytes()).as_str())
    );
    assert_eq!(
        catalog.operation_pin("babybear.play"),
        Some(digest(public.as_bytes()).as_str())
    );
    for index in 0..2 {
        let mut changed = configured.clone();
        let p = changed.trusted_extension_catalog.as_mut().unwrap();
        if index == 0 {
            p.json.push(' ');
        } else {
            p.additional[0].json.push(' ');
        }
        assert!(
            changed.extension_catalog().is_err(),
            "individual digest {index}"
        );
    }
    let duplicate = target(&private, &private);
    assert!(
        duplicate.extension_catalog().is_err(),
        "same-namespace operation conflict"
    );
    let mut raw: Value = serde_json::from_str(&public).unwrap();
    raw["contract_profile"] = json!("surface-0.2");
    // The artifact format is closed: profile selection belongs to TargetPin.
    assert!(
        target(&private, &raw.to_string())
            .extension_catalog()
            .is_err()
    );
    let mut mixed = serde_json::to_value(json!({"grant_generation":1,"delegation_generation":1,
        "trusted_extension_catalog":{"json":private,"sha256":digest(private.as_bytes())}}))
    .unwrap();
    mixed["trusted_extension_catalogs"] = json!([]);
    assert!(
        serde_json::from_value::<TargetPin>(mixed).is_err(),
        "unknown plural cannot mix or override"
    );
    // Omitted profile/empty additional preserves the legacy artifact digest.
    let single = pin(Some(&private));
    assert_eq!(single.contract_profile, crate::ContractProfile::Surface01);
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("single.wal");
    drop(
        RuntimeService::open_with_catalog(&wal, &setup(), 8, single.extension_catalog().unwrap())
            .unwrap(),
    );
    let store = DurableStore::open(&wal).unwrap();
    assert_eq!(
        store.state().unwrap()["catalog_pin"],
        digest(private.as_bytes())
    );
    assert!(
        pin(None)
            .extension_catalog()
            .unwrap()
            .operation_pin("media.intent")
            .is_none()
    );
}

#[cfg(feature = "private-ownership-foundation")]
async fn retired_wal(path: &std::path::Path) -> DurableStore {
    // DeviceHandler's bounded startup recovery pass may still own its service
    // after the caller drops the handler. Wait for actual OS custody retirement,
    // not a fixed sleep or a Weak upgrade; no other recovery error is retried.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match DurableStore::open_completed(path) {
            Ok(store) => return store,
            Err(error)
                if error
                    == "WAL already owned: lock acquisition failed because the operation would block"
                    && std::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            Err(error) => panic!("original WAL retirement: {error}"),
        }
    }
}

#[cfg(feature = "private-ownership-foundation")]
#[tokio::test]
async fn target_pin_composition_public_owner_session_and_original_wal() {
    let (private, public) = artifacts();
    let target_pin = target(&private, &public);
    let hub = iroh::SecretKey::from_bytes(&[21; 32]);
    let device = iroh::SecretKey::from_bytes(&[22; 32]).public();
    let owner = format!("coglet:{}", iroh::SecretKey::from_bytes(&[23; 32]).public());
    let source = format!(
        "surface:{}",
        iroh::SecretKey::from_bytes(&[24; 32]).public()
    );
    let kinds = vec!["media.intent".to_owned(), "media.snapshot".to_owned()];
    let actors = BTreeSet::from(["alice".to_owned()]);
    let dir = tempfile::tempdir().unwrap();
    let wal = dir
        .path()
        .join("wal")
        .join(digest(owner.as_bytes()))
        .join("state.wal");
    std::fs::create_dir_all(wal.parent().unwrap()).unwrap();
    let mut setup = setup();
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|path, _| !path.starts_with("/data/"));
    setup["manifest"]["id"] = json!(owner);
    setup["manifest"]["subscriptions"] = json!(kinds);
    setup["manifest"]["required_capabilities"] = json!(["babybear.play"]);
    let statement = json!({"purpose":"hub-ref","hub":hub.public().to_string(),
        "coglet":owner,"ref":"refs/heads/hub","old":null,"new":"a".repeat(40),
        "archive_sha256":"0".repeat(64),"generation":1});
    let preimage = coglet_proto::signing::preimage("hub-ref", &statement).unwrap();
    let identity = json!({"live_commit":"a".repeat(40),"initial":{
        "signer":hub.public().to_string(),"statement":statement,
        "signature":hex::encode(hub.sign(&preimage).to_bytes())}});
    // A synthetic installed WAL, not a claim of public signed-install/daemon execution.
    drop(
        RuntimeService::open_for_install_with_catalog(
            &wal,
            &setup,
            128,
            target_pin.extension_catalog().unwrap(),
            (
                &identity,
                &"f".repeat(32),
                &ReceiptScope {
                    actor: format!("hub:{}", hub.public()),
                    ticket: None,
                    method: "hub.install".into(),
                },
            ),
            None,
            &|| Ok(1),
        )
        .unwrap(),
    );
    let open = |pin: TargetPin| {
        DeviceHandler::new(
            DeviceConfig {
                hub: hub.public(),
                device,
                wal_root: dir.path().join("wal"),
                quarantine: dir.path().join("quarantine"),
                catalog: json!([]),
                grants: json!({}),
                kill_switch: None,
                targets: BTreeMap::from([(owner.clone(), pin)]),
                adapter: None,
                profile: None,
            },
            Authority::open(dir.path().join("authority.db")).unwrap(),
            dir.path().join("unused-validator"),
            Arc::new(|| Some(1)),
        )
        .unwrap()
    };
    let handler = open(target_pin.clone());
    assert!(
        handler
            .authorize_private_export(&owner, &source, "media.intent", "alice")
            .is_err()
    );
    assert!(
        handler
            .provision_private_owner(&owner, "surface:invalid", kinds.clone(), actors.clone())
            .await
            .is_err()
    );
    for _ in 0..2 {
        handler
            .provision_private_owner(&owner, &source, kinds.clone(), actors.clone())
            .await
            .unwrap();
    }
    assert!(
        handler
            .provision_private_owner(&owner, &source, vec!["media.*".into()], actors.clone())
            .await
            .is_err()
    );
    assert!(
        handler
            .provision_private_owner(&owner, &source, vec!["media.intent".into()], actors.clone())
            .await
            .is_err()
    );
    let foreign_source = format!(
        "surface:{}",
        iroh::SecretKey::from_bytes(&[25; 32]).public()
    );
    assert!(
        handler
            .authorize_private_export(&owner, &foreign_source, "media.intent", "alice")
            .is_err()
    );
    let service = handler.share_service(&owner).unwrap();
    assert!(Arc::ptr_eq(
        &service,
        &handler.share_service(&owner).unwrap()
    ));
    // Isolated fixture time only; no production clock or admission policy changes.
    service
        .lock()
        .unwrap()
        .test_set_clock_sample(Arc::new(|| Ok(("target-pin-test".into(), 130))));
    let mut session = SurfaceSession::with_service(
        SurfaceBinding::new(source.clone(), vec![owner.clone()]).unwrap(),
        service.clone(),
    )
    .unwrap();
    let caps = json!([
        {"name":"media.store","events":kinds,"reads":[],"actions":[],"exclusive":[],
            "schemas":{"media.intent":"https://example.invalid/media#intent","media.snapshot":"https://example.invalid/media#snapshot"}},
        {"name":"babybear.media","events":[],"reads":[],"actions":["babybear.play"],"exclusive":[],
            "schemas":{"babybear.play":"https://example.invalid/babybear#play"}}
    ]);
    for (typ, body) in [
        (
            "hello",
            json!({"surface":source,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"1".repeat(32)}),
        ),
        (
            "capabilities",
            json!({"revision":1,"clock":1000,"entries":caps,"correlation_id":"2".repeat(32)}),
        ),
        (
            "grants",
            json!({"epoch":900,"entries":[{"coglet":owner,"operations":["media.intent","media.snapshot","babybear.play"],"resources":[],"expires":100_000_000}],"correlation_id":"3".repeat(32)}),
        ),
    ] {
        assert_eq!(
            session.send(&cbor(&json!({"type":typ,"body":body})).unwrap(), 100),
            0,
            "{typ}"
        );
    }
    session.pop().unwrap();
    for (index, (kind, payload)) in [
        ("media.intent", json!({"service":"spotify"})),
        ("media.snapshot", json!({"state":"paused"})),
    ]
    .into_iter()
    .enumerate()
    {
        let event = json!({"source":source,"kind":kind,"seq":index+1,"logical_time":1201+index,
            "payload":payload,"correlation_id":"4".repeat(32)});
        assert_eq!(
            session.send(&cbor(&json!({"type":"event","body":event})).unwrap(), 130),
            0,
            "{kind}"
        );
    }
    {
        let g = service.lock().unwrap();
        assert_eq!(g.queued(), 2);
        assert_eq!(
            g.catalog.operation_pin("babybear.play"),
            Some(digest(public.as_bytes()).as_str())
        );
    }
    assert!(
        handler
            .authorize_private_export(&owner, &source, "media.intent", "bob")
            .is_err()
    );
    let permit = handler
        .authorize_private_export(&owner, &source, "media.intent", "alice")
        .unwrap();
    handler.recheck_private_export(&permit).unwrap();
    drop(permit);
    handler
        .unbind_private_actor(&owner, &source, "alice")
        .await
        .unwrap();
    assert!(
        handler
            .authorize_private_export(&owner, &source, "media.intent", "alice")
            .is_err()
    );
    drop(session);
    drop(service);
    drop(handler);
    {
        let store = retired_wal(&wal).await;
        let state = store.state().unwrap();
        assert_eq!(
            state["catalog_pin"],
            target_pin.extension_catalog().unwrap().pin().unwrap()
        );
        assert_eq!(state["private_bindings"][&source]["epoch"], 1);
        assert_eq!(
            state["private_bindings"][&source]["role"]["kinds"],
            json!(kinds)
        );
        assert_eq!(
            state["private_bindings"][&source]["role"]["actors"],
            json!([])
        );
        assert_eq!(state["private_bindings"][&source]["export_revision"], 1);
    }
    // Retire the original service, then reopen the SAME composite-pinned WAL.
    let handler = open(target_pin.clone());
    assert_eq!(
        handler
            .private_status(&owner, &source)
            .await
            .unwrap()
            .unwrap()
            .epoch,
        1
    );
    // Reprovisioning cannot reset the durable revocation revision.
    assert!(
        handler
            .provision_private_owner(&owner, &source, kinds.clone(), actors)
            .await
            .is_err()
    );
    assert!(
        handler
            .authorize_private_export(&owner, &source, "media.intent", "alice")
            .is_err()
    );
    drop(handler);
    drop(retired_wal(&wal).await);
    let before = std::fs::read(&wal).unwrap();
    let mut wrong = target_pin.clone();
    wrong
        .trusted_extension_catalog
        .as_mut()
        .unwrap()
        .additional
        .clear();
    let handler = open(wrong);
    let error = handler
        .provision_private_owner(&owner, &source, kinds, BTreeSet::new())
        .await
        .unwrap_err();
    assert_eq!(
        error,
        "original WAL origin/catalog/profile pins differ from configuration"
    );
    drop(handler);
    drop(retired_wal(&wal).await);
    assert_eq!(std::fs::read(&wal).unwrap(), before);
    let mut wrong_profile = target_pin;
    wrong_profile.contract_profile = crate::ContractProfile::Surface02;
    let handler = open(wrong_profile);
    assert_eq!(
        handler.private_status(&owner, &source).await.unwrap_err(),
        "installed target contract profile mismatch"
    );
    drop(handler);
    drop(retired_wal(&wal).await);
    assert_eq!(std::fs::read(&wal).unwrap(), before);
}
