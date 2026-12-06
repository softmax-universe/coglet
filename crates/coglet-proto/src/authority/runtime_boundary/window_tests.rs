use super::*;
use crate::signing;
use serde_json::json;

struct Fixture {
    authority: Authority,
    hub: EndpointId,
    device: EndpointId,
    coglet: String,
    scope: Scope,
    grant: Grant,
    signed: Value,
}

impl Fixture {
    fn new(expiry: [u64; 3], methods: &[&str]) -> Self {
        let authority = Authority::open(":memory:").unwrap();
        let owner = SecretKey::from_bytes(&[1; 32]);
        let hub = SecretKey::from_bytes(&[2; 32]).public();
        let device = SecretKey::from_bytes(&[3; 32]).public();
        let coglet = format!("coglet:{}", owner.public());
        let scope = Scope {
            actor: format!("coglet:{}", SecretKey::from_bytes(&[4; 32]).public()),
            ticket: Some("aa".repeat(16)),
        };
        let grant = Grant {
            method: "hub.start".into(),
            target: Some(coglet.clone()),
            expires: u64::MAX,
            generation: 7,
        };
        let statement = json!({
            "purpose":"delegation", "coglet":coglet,
            "hub":hub.to_string(), "device":device.to_string(),
            "generation":13, "expires":expiry[2], "methods":methods,
        });
        let signature = owner.sign(&signing::preimage("delegation", &statement).unwrap());
        let signed = json!({"statement":statement,"signer":owner.public().to_string(),
            "signature":hex::encode(signature.to_bytes())});
        {
            let state = authority.0.lock().unwrap();
            state
                .db
                .execute("INSERT INTO proto_peers VALUES(?1)", [hub.to_string()])
                .unwrap();
            state
                .db
                .execute(
                    "INSERT INTO proto_grants VALUES(?1,?2,?3,?4,'7')",
                    params![hub.to_string(), grant.method, coglet, expiry[0].to_string()],
                )
                .unwrap();
            state
                .db
                .execute(
                    "INSERT INTO proto_scopes VALUES(?1,?2,?3,?4,?5,?6,'7')",
                    params![
                        hub.to_string(),
                        scope.actor,
                        scope.ticket,
                        grant.method,
                        coglet,
                        expiry[1].to_string()
                    ],
                )
                .unwrap();
            state
                .db
                .execute(
                    "INSERT INTO proto_delegations VALUES(?1,?2,'delegation',?3,'13',?4,1)",
                    params![
                        hub.to_string(),
                        coglet,
                        device.to_string(),
                        signed.to_string()
                    ],
                )
                .unwrap();
        }
        Self {
            authority,
            hub,
            device,
            coglet,
            scope,
            grant,
            signed,
        }
    }

    fn window<'tx, 'db>(
        &self,
        tx: &'tx rusqlite::Transaction<'db>,
        now: Option<u64>,
    ) -> Result<RuntimeAuthorizationWindow<'tx, 'db>> {
        Authority::authorize_runtime_window_in(
            tx,
            self.hub,
            self.device,
            &self.coglet,
            &self.scope,
            &self.grant,
            13,
            now,
        )
    }
}

#[test]
fn runtime_window_each_actual_expiry_is_exclusive_and_clock_is_fail_closed() {
    for index in 0..3 {
        let mut expiry = [1000; 3];
        expiry[index] = 100;
        let f = Fixture::new(expiry, &["hub.start"]);
        let mut state = f.authority.0.lock().unwrap();
        let tx = state.db.transaction().unwrap();
        let window = f.window(&tx, Some(50)).unwrap();
        assert_eq!(window.check_at(Some(50)), Ok(()));
        assert_eq!(window.check_at(Some(99)), Ok(()));
        for now in [None, Some(49), Some(100), Some(101), Some(u64::MAX)] {
            assert_eq!(
                window.check_at(now),
                Err(AuthorityError::PermissionDenied),
                "index={index}, now={now:?}"
            );
        }
        assert!(matches!(
            f.window(&tx, None),
            Err(AuthorityError::PermissionDenied)
        ));
        assert!(matches!(
            f.window(&tx, Some(100)),
            Err(AuthorityError::PermissionDenied)
        ));
        assert_eq!(
            Authority::authorize_runtime_in(
                &tx,
                f.hub,
                f.device,
                &f.coglet,
                &f.scope,
                &f.grant,
                13,
                Some(99)
            ),
            Ok(())
        );
        assert_eq!(
            Authority::authorize_runtime_in(
                &tx,
                f.hub,
                f.device,
                &f.coglet,
                &f.scope,
                &f.grant,
                13,
                Some(100)
            ),
            Err(AuthorityError::PermissionDenied)
        );
    }
}

#[test]
fn runtime_window_current_rows_not_passed_grant_expiry_and_no_sql_recheck() {
    let mut f = Fixture::new([1000; 3], &["hub.start"]);
    f.grant.expires = 1; // A stale passed expiry cannot override current rows.
    let mut state = f.authority.0.lock().unwrap();
    let tx = state.db.transaction().unwrap();
    tx.execute("UPDATE proto_grants SET expires='80'", [])
        .unwrap();
    tx.execute("UPDATE proto_scopes SET expires='90'", [])
        .unwrap();
    let window = f.window(&tx, Some(50)).unwrap();
    // Deliberate same-transaction mutation proves check_at uses only bounds.
    // Production callers must not mutate authority after admission.
    tx.execute_batch(
        "DROP TABLE proto_grants; DROP TABLE proto_scopes; DROP TABLE proto_delegations;",
    )
    .unwrap();
    assert_eq!(window.check_at(Some(79)), Ok(()));
    assert_eq!(
        window.check_at(Some(80)),
        Err(AuthorityError::PermissionDenied)
    );
}

#[test]
fn runtime_window_alias_cutoff_bounds_the_entire_verified_proof() {
    let cutoff = crate::manage_names::ALIAS_CUTOFF_UNIX_SECONDS;
    for (methods, bound) in [
        (vec!["hub.start", "debug.read"], cutoff),
        (vec!["hub.start", "manage.read"], cutoff + 100),
    ] {
        let f = Fixture::new([cutoff + 100; 3], &methods);
        let mut state = f.authority.0.lock().unwrap();
        let tx = state.db.transaction().unwrap();
        let window = f.window(&tx, Some(cutoff - 1)).unwrap();
        assert_eq!(window.check_at(Some(bound - 1)), Ok(()));
        assert_eq!(
            window.check_at(Some(bound)),
            Err(AuthorityError::PermissionDenied)
        );
        assert_eq!(f.window(&tx, Some(cutoff)).is_ok(), bound != cutoff);
    }
}

#[test]
fn runtime_window_preserves_exact_current_authority_and_signed_checks() {
    let mutations = [
        "DELETE FROM proto_peers",
        "DELETE FROM proto_grants",
        "DELETE FROM proto_scopes",
        "DELETE FROM proto_delegations",
        "UPDATE proto_grants SET generation='8'",
        "UPDATE proto_scopes SET generation='8'",
        "UPDATE proto_grants SET expires='invalid'",
        "UPDATE proto_scopes SET expires='invalid'",
        "UPDATE proto_scopes SET actor='other'",
        "UPDATE proto_scopes SET ticket=''",
        "INSERT INTO proto_ended_tickets SELECT actor,ticket FROM proto_scopes",
        "UPDATE proto_delegations SET active=0",
        "UPDATE proto_delegations SET device='other'",
    ];
    for sql in mutations {
        let f = Fixture::new([1000; 3], &["hub.start"]);
        let mut state = f.authority.0.lock().unwrap();
        let tx = state.db.transaction().unwrap();
        tx.execute_batch(sql).unwrap();
        assert!(
            matches!(
                f.window(&tx, Some(50)),
                Err(AuthorityError::PermissionDenied)
            ),
            "{sql}"
        );
    }
    // Real signatures with absent method are not sufficient authority.
    let f = Fixture::new([1000; 3], &["hub.stop"]);
    let mut state = f.authority.0.lock().unwrap();
    let tx = state.db.transaction().unwrap();
    assert!(matches!(
        f.window(&tx, Some(50)),
        Err(AuthorityError::PermissionDenied)
    ));
}

#[test]
fn runtime_window_verifies_signature_bindings_and_generation() {
    for field in ["hub", "device", "coglet", "generation", "signature"] {
        let mut f = Fixture::new([1000; 3], &["hub.start"]);
        if field == "signature" {
            f.signed["signature"] = json!("00".repeat(64));
        } else if field == "generation" {
            f.signed["statement"][field] = json!(14);
        } else {
            let other = SecretKey::from_bytes(&[9; 32]).public();
            f.signed["statement"][field] = if field == "coglet" {
                json!(format!("coglet:{other}"))
            } else {
                json!(other.to_string())
            };
        }
        if field != "signature" {
            // Valid signatures still must match the exact selected binding and
            // requested generation, not merely pass cryptographic verification.
            let owner = SecretKey::from_bytes(&[1; 32]);
            let signature =
                owner.sign(&signing::preimage("delegation", &f.signed["statement"]).unwrap());
            f.signed["signature"] = json!(hex::encode(signature.to_bytes()));
        }
        let mut state = f.authority.0.lock().unwrap();
        let tx = state.db.transaction().unwrap();
        tx.execute(
            "UPDATE proto_delegations SET signed=?1",
            [f.signed.to_string()],
        )
        .unwrap();
        assert!(
            matches!(
                f.window(&tx, Some(50)),
                Err(AuthorityError::PermissionDenied)
            ),
            "{field}"
        );
    }
    let f = Fixture::new([1000; 3], &["hub.start"]);
    let mut state = f.authority.0.lock().unwrap();
    let tx = state.db.transaction().unwrap();
    assert!(matches!(
        Authority::authorize_runtime_window_in(
            &tx,
            f.hub,
            f.device,
            &f.coglet,
            &f.scope,
            &f.grant,
            14,
            Some(50)
        ),
        Err(AuthorityError::PermissionDenied)
    ));
}

#[test]
fn runtime_window_transaction_rollback_does_not_publish_authority_changes() {
    let f = Fixture::new([1000; 3], &["hub.start"]);
    let mut state = f.authority.0.lock().unwrap();
    {
        let tx = state.db.transaction().unwrap();
        tx.execute("UPDATE proto_grants SET expires='60'", [])
            .unwrap();
        let window = f.window(&tx, Some(50)).unwrap();
        assert_eq!(
            window.check_at(Some(60)),
            Err(AuthorityError::PermissionDenied)
        );
        // Window is no longer used: the transaction can now roll back.
        tx.rollback().unwrap();
    }
    let tx = state.db.transaction().unwrap();
    assert_eq!(f.window(&tx, Some(60)).unwrap().check_at(Some(999)), Ok(()));
}
