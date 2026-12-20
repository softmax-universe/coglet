//! Provisioned aliases are canonical SQL keys, never additional authority.
use coglet_proto::{
    authority::{Authority, AuthorityError, Grant, Scope},
    manage_names::ALIAS_CUTOFF_UNIX_SECONDS as CUT,
};
use iroh::SecretKey;
use std::time::Duration;

fn grant(method: &str) -> Grant {
    Grant {
        method: method.into(),
        target: Some(format!("coglet:{}", SecretKey::generate().public())),
        expires: CUT + 100,
        generation: 1,
    }
}

#[test]
fn operator_transactions_canonicalize_invites_updates_and_revocation_tombstones() {
    use coglet_proto::authority::LocalInvite;
    use sha2::{Digest, Sha256};
    let path = std::env::temp_dir().join(format!(
        "coglet-operator-alias-{}.sqlite",
        SecretKey::generate().public()
    ));
    let a = Authority::open(&path).unwrap();
    let peer = SecretKey::generate().public();
    let mut db = rusqlite::Connection::open(&path).unwrap();
    let old = grant("debug.pause");
    let mut canonical = old.clone();
    canonical.method = "manage.pause".into();
    let secret = hex::encode(SecretKey::generate().to_bytes());
    let hash = hex::encode(Sha256::digest(secret.as_bytes()));
    let window = "ab".repeat(16);
    a.configure_local::<_, AuthorityError>(|config| {
        let tx = db.transaction()?;
        config.window_in(&tx, &window, 30000)?;
        let pair = [old.clone(), canonical.clone()];
        assert!(
            config
                .invite_in(
                    &tx,
                    LocalInvite {
                        window_id: &window,
                        peer,
                        hash: &hash,
                        ttl_ms: 30000,
                        grants: &pair
                    },
                    Some(CUT - 1)
                )
                .is_err()
        );
        config.invite_in(
            &tx,
            LocalInvite {
                window_id: &window,
                peer,
                hash: &hash,
                ttl_ms: 30000,
                grants: std::slice::from_ref(&old),
            },
            Some(CUT - 1),
        )?;
        tx.commit()?;
        Ok(())
    })
    .unwrap();
    a.enroll(peer, Some(&secret)).unwrap();
    let tx = db.transaction().unwrap();
    Authority::configure_grant_in(&tx, peer, &canonical, Some(CUT - 1)).unwrap();
    let mut changed = old.clone();
    changed.expires += 1;
    assert!(
        Authority::configure_grant_in(&tx, peer, &changed, Some(CUT - 1)).is_err(),
        "alias cannot bypass same-generation immutability"
    );
    assert!(Authority::configure_grant_in(&tx, peer, &old, Some(CUT)).is_err());
    assert!(Authority::configure_grant_in(&tx, peer, &canonical, None).is_err());
    assert!(
        Authority::revoke_grant_in_at(&tx, peer, &old.method, old.target.as_deref(), 2, Some(CUT))
            .is_err()
    );
    Authority::revoke_grant_in_at(
        &tx,
        peer,
        &old.method,
        old.target.as_deref(),
        2,
        Some(CUT - 1),
    )
    .unwrap();
    Authority::revoke_grant_in(&tx, peer, &canonical.method, canonical.target.as_deref(), 2)
        .unwrap();
    assert!(
        Authority::configure_grant_in(&tx, peer, &old, Some(CUT - 1)).is_err(),
        "old provisioning cannot resurrect tombstone"
    );
    tx.commit().unwrap();
    assert!(
        a.authorize(
            peer,
            &canonical.method,
            canonical.target.as_deref(),
            Some(CUT - 1),
            1
        )
        .is_err()
    );
    drop(a);
    let a = Authority::open(&path).unwrap();
    assert!(
        a.authorize(
            peer,
            &canonical.method,
            canonical.target.as_deref(),
            Some(CUT - 1),
            2
        )
        .is_err()
    );
    let retained: (String, String, String) = db
        .query_row(
            "SELECT method,expires,generation FROM proto_grants",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(retained, ("manage.pause".into(), "0".into(), "2".into()));
    drop(a);
    drop(db);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn runtime_alias_input_is_canonical_under_writer_and_expires_before_effect() {
    use coglet_proto::signing;
    use serde_json::json;
    let a = Authority::open(":memory:").unwrap();
    let hub = SecretKey::generate();
    let device = SecretKey::generate();
    let coglet = SecretKey::generate();
    let target = format!("coglet:{}", coglet.public());
    let statement = json!({"purpose":"delegation", "hub":hub.public().to_string(), "device":device.public().to_string(), "coglet":target, "generation":1, "expires":CUT+100, "methods":["manage.pause"]});
    let proof = json!({"statement":statement, "signer":coglet.public().to_string(), "signature":hex::encode(coglet.sign(&signing::preimage("delegation", &statement).unwrap()).to_bytes())});
    a.accept_delegation(hub.public(), device.public(), &target, &proof, || {
        Some(CUT - 1)
    })
    .unwrap();
    let mut old = grant("debug.pause");
    old.target = Some(target.clone());
    let canonical = Grant {
        method: "manage.pause".into(),
        ..old.clone()
    };
    let scope = Scope {
        actor: format!("hub:{}", hub.public()),
        ticket: None,
    };
    a.open_window(Duration::from_secs(30)).unwrap();
    let invite = a
        .issue_invite_at(
            hub.public(),
            Duration::from_secs(30),
            vec![old.clone()],
            Some(CUT - 1),
        )
        .unwrap();
    a.enroll(hub.public(), Some(&invite)).unwrap();
    a.provision_scope_at(hub.public(), &scope, &old, Some(CUT - 1))
        .unwrap();
    let clock = std::cell::Cell::new(Some(CUT - 1));
    a.runtime_boundary(
        hub.public(),
        device.public(),
        &target,
        &scope,
        &old,
        1,
        None,
        || clock.get(),
        |raw, recheck| {
            assert_eq!(raw, &proof);
            assert_eq!(recheck().unwrap(), CUT - 1);
            clock.set(Some(CUT));
            assert!(
                recheck().is_err(),
                "canonical delegation does not extend an alias request"
            );
            Ok(())
        },
    )
    .unwrap();
    assert!(
        a.runtime_boundary(
            hub.public(),
            device.public(),
            &target,
            &scope,
            &old,
            1,
            None,
            || Some(CUT),
            |_, _| -> Result<(), String> { panic!("expired request entered application") }
        )
        .is_err()
    );
    a.runtime_boundary(
        hub.public(),
        device.public(),
        &target,
        &scope,
        &canonical,
        1,
        None,
        || Some(CUT),
        |_, recheck| {
            assert_eq!(recheck().unwrap(), CUT);
            Ok(())
        },
    )
    .unwrap();
}

#[test]
fn provisioned_aliases_share_canonical_keys_and_exact_scope_across_reopen() {
    let path = std::env::temp_dir().join(format!(
        "coglet-grant-alias-{}.sqlite",
        SecretKey::generate().public()
    ));
    let a = Authority::open(&path).unwrap();
    let peer = SecretKey::generate().public();
    let scope = Scope {
        actor: format!("hub:{peer}"),
        ticket: Some("ab".repeat(16)),
    };
    let old = grant("debug.read");
    let mut canonical = old.clone();
    canonical.method = "manage.read".into();
    a.open_window(Duration::from_secs(30)).unwrap();
    let invite = a
        .issue_invite_at(
            peer,
            Duration::from_secs(30),
            vec![old.clone()],
            Some(CUT - 1),
        )
        .unwrap();
    a.enroll(peer, Some(&invite)).unwrap();
    a.provision_scope_at(peer, &scope, &old, Some(CUT - 1))
        .unwrap();
    for method in ["debug.read", "manage.read"] {
        a.authorize(peer, method, old.target.as_deref(), Some(CUT - 1), 1)
            .unwrap();
        let mut request = old.clone();
        request.method = method.into();
        a.authorize_scope(peer, &scope, &request, Some(CUT - 1))
            .unwrap();
    }
    assert!(
        a.provision_scope(peer, &scope, &canonical).is_err(),
        "no duplicate canonical grant"
    );
    drop(a);
    let db = rusqlite::Connection::open(&path).unwrap();
    for table in ["proto_grants", "proto_scopes"] {
        let methods: String = db
            .query_row(
                &format!("SELECT group_concat(method) FROM {table}"),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(methods, "manage.read");
    }
    let retained: String = db
        .query_row("SELECT grants FROM proto_invites", [], |r| r.get(0))
        .unwrap();
    assert!(!retained.contains("debug.read"));
    drop(db);
    let a = Authority::open(&path).unwrap();
    a.authorize_scope(peer, &scope, &canonical, Some(CUT))
        .unwrap();
    assert_eq!(
        a.authorize_scope(peer, &scope, &old, Some(CUT)),
        Err(AuthorityError::PermissionDenied)
    );
    assert_eq!(
        a.authorize_scope(peer, &scope, &canonical, None),
        Err(AuthorityError::PermissionDenied)
    );
    assert_eq!(
        a.authorize(
            peer,
            "manage.write",
            old.target.as_deref(),
            Some(CUT - 1),
            1
        ),
        Err(AuthorityError::PermissionDenied)
    );
    assert_eq!(
        a.authorize(peer, "manage.read", old.target.as_deref(), Some(CUT - 1), 2),
        Err(AuthorityError::PermissionDenied)
    );
    let absent_ticket = Scope {
        actor: scope.actor.clone(),
        ticket: None,
    };
    assert_eq!(
        a.authorize_scope(peer, &absent_ticket, &canonical, Some(CUT - 1)),
        Err(AuthorityError::PermissionDenied)
    );
    a.end_ticket(&scope).unwrap();
    assert_eq!(
        a.authorize_scope(peer, &scope, &canonical, Some(CUT - 1)),
        Err(AuthorityError::PermissionDenied)
    );
    assert_eq!(
        a.provision_scope(peer, &scope, &canonical),
        Err(AuthorityError::PermissionDenied)
    );
    drop(a);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn alias_provisioning_requires_time_and_rejects_removed_methods_and_collisions_atomically() {
    let a = Authority::open(":memory:").unwrap();
    let peer = SecretKey::generate().public();
    let scope = Scope {
        actor: format!("hub:{peer}"),
        ticket: None,
    };
    a.open_window(Duration::from_secs(30)).unwrap();
    for now in [None, Some(CUT), Some(CUT + 1)] {
        for old in ["debug.read", "debug.write", "debug.pause", "debug.step"] {
            let g = grant(old);
            assert!(
                a.issue_invite_at(peer, Duration::from_secs(30), vec![g.clone()], now)
                    .is_err()
            );
            assert!(a.provision_scope_at(peer, &scope, &g, now).is_err());
        }
    }
    for method in [
        coglet_proto::retired_method::RetiredMethod::CodePush.as_str(),
        coglet_proto::retired_method::RetiredMethod::Fetch.as_str(),
        coglet_proto::retired_method::RetiredMethod::Refs.as_str(),
        "manage.unknown",
        "manage.*",
    ] {
        let g = grant(method);
        assert!(
            a.issue_invite_at(
                peer,
                Duration::from_secs(30),
                vec![g.clone()],
                Some(CUT - 1)
            )
            .is_err()
        );
        assert!(
            a.provision_scope_at(peer, &scope, &g, Some(CUT - 1))
                .is_err()
        );
    }
    let old = grant("debug.read");
    assert!(
        a.issue_invite(peer, Duration::from_secs(30), vec![old.clone()])
            .is_err()
    );
    let mut canonical = old.clone();
    canonical.method = "manage.read".into();
    assert!(
        a.issue_invite_at(
            peer,
            Duration::from_secs(30),
            vec![old, canonical.clone()],
            Some(CUT - 1)
        )
        .is_err()
    );
    // Failed duplicate admission left the peer enrollable with one exact grant.
    let invite = a
        .issue_invite(peer, Duration::from_secs(30), vec![canonical.clone()])
        .unwrap();
    a.enroll(peer, Some(&invite)).unwrap();
    a.provision_scope(peer, &scope, &canonical).unwrap();
    a.authorize_scope(peer, &scope, &canonical, Some(CUT))
        .unwrap();
}
