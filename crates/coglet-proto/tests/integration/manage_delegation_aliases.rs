//! Original signed bytes are immutable; only verified method authority is projected.
use coglet_proto::{authority::Authority, manage_names::ALIAS_CUTOFF_UNIX_SECONDS as CUT, signing};
use iroh::SecretKey;
use serde_json::{Value, json};

fn signed(key: &SecretKey, hub: &SecretKey, device: &SecretKey, methods: &[&str]) -> Value {
    let statement = json!({"purpose":"delegation","hub":hub.public().to_string(),
        "device":device.public().to_string(),"coglet":format!("coglet:{}",key.public()),
        "generation":1,"expires":CUT+100,"methods":methods});
    let signature = key.sign(&signing::preimage("delegation", &statement).unwrap());
    json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(signature.to_bytes())})
}

#[test]
fn install_projection_checks_original_signature_cutoff_and_closed_envelope_without_mutation() {
    let key = SecretKey::generate();
    let hub = SecretKey::generate();
    let device = SecretKey::generate();
    let proof = signed(&key, &hub, &device, &["hub.install", "debug.read"]);
    let request = json!({"method":"hub.install", "correlation_id":"ab".repeat(16),
        "target":format!("coglet:{}",key.public()), "context":{"actor":format!("hub:{}",hub.public())},
        "params":{"initial":"aa".repeat(32),"delegation":proof}, "timeout_ms":10000});
    let original = request.clone();
    signing::validate_install_request(&request, Some(CUT - 1)).unwrap();
    assert_eq!(request, original);
    assert!(signing::validate_install_request(&request, Some(CUT)).is_err());
    assert!(signing::validate_install_request(&request, None).is_err());
    let mut rewritten = request.clone();
    rewritten["params"]["delegation"]["statement"]["methods"] =
        json!(["hub.install", "manage.read"]);
    assert!(signing::validate_install_request(&rewritten, Some(CUT - 1)).is_err());
    for pointer in [
        "/extra",
        "/params/extra",
        "/params/delegation/extra",
        "/params/delegation/statement/extra",
    ] {
        let mut extra = request.clone();
        let (parent, field) = pointer.rsplit_once('/').unwrap();
        extra
            .pointer_mut(parent)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert(field.into(), json!(true));
        assert!(
            signing::validate_install_request(&extra, Some(CUT - 1)).is_err(),
            "{pointer}"
        );
    }
    let mut wrong_target = request.clone();
    wrong_target["target"] = json!(format!("coglet:{}", SecretKey::generate().public()));
    assert!(signing::validate_install_request(&wrong_target, Some(CUT - 1)).is_err());
    let mut legacy = request.clone();
    legacy["params"]["initial"] = json!({"statement":{}});
    assert!(signing::validate_install_request(&legacy, Some(CUT - 1)).is_err());
    let mut canonical = request;
    canonical["params"]["delegation"] =
        signed(&key, &hub, &device, &["hub.install", "manage.read"]);
    signing::validate_install_request(&canonical, Some(CUT)).unwrap();
    signing::validate_install_request(&canonical, None).unwrap();
}

#[test]
fn verified_original_alias_methods_authorize_only_the_same_canonical_method_until_cutoff() {
    let path = std::env::temp_dir().join(format!(
        "coglet-manage-alias-{}.sqlite",
        SecretKey::generate().public()
    ));
    let authority = Authority::open(&path).unwrap();
    let key = SecretKey::generate();
    let hub = SecretKey::generate();
    let device = SecretKey::generate();
    let proof = signed(&key, &hub, &device, &["debug.read", "manage.pause"]);
    let coglet = format!("coglet:{}", key.public());
    authority
        .accept_delegation(hub.public(), device.public(), &coglet, &proof, || {
            Some(CUT - 1)
        })
        .unwrap();
    authority
        .authorize_delegation(
            hub.public(),
            device.public(),
            &coglet,
            "manage.read",
            || Some(CUT - 1),
            1,
        )
        .unwrap();
    authority
        .authorize_delegation(
            hub.public(),
            device.public(),
            &coglet,
            "debug.read",
            || Some(CUT - 1),
            1,
        )
        .unwrap();
    assert!(
        authority
            .authorize_delegation(
                hub.public(),
                device.public(),
                &coglet,
                "manage.write",
                || Some(CUT - 1),
                1
            )
            .is_err()
    );
    assert!(
        authority
            .authorize_delegation(
                hub.public(),
                device.public(),
                &coglet,
                "manage.read",
                || Some(CUT),
                1
            )
            .is_err()
    );
    assert!(
        authority
            .authorize_delegation(
                hub.public(),
                device.public(),
                &coglet,
                "manage.read",
                || None,
                1
            )
            .is_err()
    );
    let grant = coglet_proto::authority::Grant {
        method: "manage.read".into(),
        target: Some(coglet.clone()),
        expires: CUT + 100,
        generation: 1,
    };
    let scope = coglet_proto::authority::Scope {
        actor: format!("hub:{}", hub.public()),
        ticket: None,
    };
    authority
        .open_window(std::time::Duration::from_secs(30))
        .unwrap();
    let invite = authority
        .issue_invite(
            hub.public(),
            std::time::Duration::from_secs(30),
            vec![grant.clone()],
        )
        .unwrap();
    authority.enroll(hub.public(), Some(&invite)).unwrap();
    authority
        .provision_scope(hub.public(), &scope, &grant)
        .unwrap();
    let clock = std::cell::Cell::new(CUT - 1);
    authority
        .runtime_boundary(
            hub.public(),
            device.public(),
            &coglet,
            &scope,
            &grant,
            1,
            None,
            || Some(clock.get()),
            |raw, recheck| {
                assert_eq!(
                    raw, &proof,
                    "application sees original signed proof, not schema projection"
                );
                assert_eq!(recheck().unwrap(), CUT - 1);
                clock.set(CUT);
                assert!(
                    recheck().is_err(),
                    "original alias authority cannot survive cutoff while a boundary is held"
                );
                Ok(())
            },
        )
        .unwrap();
    drop(authority);
    let db = rusqlite::Connection::open(&path).unwrap();
    let retained: String = db
        .query_row("SELECT signed FROM proto_delegations", [], |r| r.get(0))
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&retained).unwrap(), proof);
    drop(db);
    let reopened = Authority::open(&path).unwrap();
    reopened
        .authorize_delegation(
            hub.public(),
            device.public(),
            &coglet,
            "manage.read",
            || Some(CUT - 1),
            1,
        )
        .unwrap();
    assert!(
        reopened
            .accept_delegation(hub.public(), device.public(), &coglet, &proof, || Some(CUT))
            .is_err()
    );
    drop(reopened);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn rewriting_signed_aliases_before_verification_cannot_borrow_the_original_signature() {
    let authority = Authority::open(":memory:").unwrap();
    let key = SecretKey::generate();
    let hub = SecretKey::generate();
    let device = SecretKey::generate();
    let original = signed(&key, &hub, &device, &["debug.read"]);
    let mut rewritten = original.clone();
    rewritten["statement"]["methods"] = json!(["manage.read"]);
    let coglet = format!("coglet:{}", key.public());
    assert!(
        authority
            .accept_delegation(hub.public(), device.public(), &coglet, &rewritten, || Some(
                CUT - 1
            ))
            .is_err()
    );
    authority
        .accept_delegation(hub.public(), device.public(), &coglet, &original, || {
            Some(CUT - 1)
        })
        .unwrap();
}

#[test]
fn current_delegations_reject_removed_methods_and_keep_canonical_names_after_cutoff() {
    for methods in [
        vec![coglet_proto::retired_method::RetiredMethod::CodePush.as_str()],
        vec![
            "debug.read",
            coglet_proto::retired_method::RetiredMethod::Fetch.as_str(),
        ],
    ] {
        let authority = Authority::open(":memory:").unwrap();
        let key = SecretKey::generate();
        let hub = SecretKey::generate();
        let device = SecretKey::generate();
        let proof = signed(&key, &hub, &device, &methods);
        let coglet = format!("coglet:{}", key.public());
        assert!(
            authority
                .accept_delegation(hub.public(), device.public(), &coglet, &proof, || Some(
                    CUT - 1
                ))
                .is_err(),
            "{methods:?}"
        );
    }
    let authority = Authority::open(":memory:").unwrap();
    let key = SecretKey::generate();
    let hub = SecretKey::generate();
    let device = SecretKey::generate();
    let proof = signed(&key, &hub, &device, &["manage.read"]);
    let coglet = format!("coglet:{}", key.public());
    authority
        .accept_delegation(hub.public(), device.public(), &coglet, &proof, || Some(CUT))
        .unwrap();
    authority
        .authorize_delegation(
            hub.public(),
            device.public(),
            &coglet,
            "manage.read",
            || Some(CUT),
            1,
        )
        .unwrap();
    assert!(
        authority
            .authorize_delegation(
                hub.public(),
                device.public(),
                &coglet,
                "debug.read",
                || Some(CUT),
                1
            )
            .is_err()
    );
}
