use coglet_proto::{
    authority::{Authority, AuthorityError, Grant, RetainedGrant, RetainedScope, Scope},
    signing,
};
use iroh::SecretKey;
use rusqlite::{Connection, TransactionBehavior};
use serde_json::{Value, json};
use std::time::Duration;

struct Fixture {
    root: std::path::PathBuf,
    hub: SecretKey,
    device: SecretKey,
    guest: SecretKey,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
impl Fixture {
    fn new() -> Self {
        let f = Self {
            root: {
                let path = std::env::temp_dir()
                    .join(format!("coglet-renewal-{}", SecretKey::generate().public()));
                std::fs::create_dir(&path).unwrap();
                path
            },
            hub: SecretKey::generate(),
            device: SecretKey::generate(),
            guest: SecretKey::generate(),
        };
        let a = f.authority();
        a.open_window(Duration::from_secs(30)).unwrap();
        let invite = a
            .issue_invite(
                f.hub.public(),
                Duration::from_secs(30),
                f.grants().iter().map(|g| g.grant.clone()).collect(),
            )
            .unwrap();
        a.enroll(f.hub.public(), Some(&invite)).unwrap();
        for g in f.grants() {
            for s in g.scopes {
                a.provision_scope(f.hub.public(), &s.scope, &g.grant)
                    .unwrap();
            }
        }
        a.accept_delegation(
            f.hub.public(),
            f.device.public(),
            &f.target(),
            &f.signed(1, 100),
            || Some(10),
        )
        .unwrap();
        f
    }
    fn target(&self) -> String {
        format!("coglet:{}", self.guest.public())
    }
    fn authority(&self) -> Authority {
        Authority::open(self.root.join("store.db")).unwrap()
    }
    fn db(&self) -> Connection {
        Connection::open(self.root.join("store.db")).unwrap()
    }
    fn scope(&self) -> Scope {
        Scope {
            actor: format!("hub:{}", self.device.public()),
            ticket: Some("11".repeat(16)),
        }
    }
    fn grants(&self) -> Vec<RetainedGrant> {
        ["hub.inbox", "manage.pause", "manage.step"]
            .iter()
            .map(|m| RetainedGrant {
                grant: Grant {
                    method: (*m).into(),
                    target: Some(self.target()),
                    expires: 100,
                    generation: 1,
                },
                scopes: vec![RetainedScope {
                    scope: self.scope(),
                    expires: 100,
                    generation: 1,
                }],
            })
            .collect()
    }
    fn signed(&self, generation: u64, expires: u64) -> Value {
        self.sign(json!({"purpose":"delegation","hub":self.hub.public().to_string(),"device":self.device.public().to_string(),"coglet":self.target(),"generation":generation,"expires":expires,"methods":["hub.inbox","manage.pause","manage.step"]}))
    }
    fn sign(&self, statement: Value) -> Value {
        let signature = self
            .guest
            .sign(&signing::preimage("delegation", &statement).unwrap());
        json!({"statement":statement,"signer":self.guest.public().to_string(),"signature":hex::encode(signature.to_bytes())})
    }
    fn snapshot(&self) -> Vec<String> {
        let db = self.db();
        [
            "SELECT * FROM proto_peers ORDER BY peer",
            "SELECT * FROM proto_grants ORDER BY peer,method,target",
            "SELECT * FROM proto_scopes ORDER BY peer,actor,ticket,method,target",
            "SELECT * FROM proto_delegations ORDER BY hub,coglet",
            "SELECT * FROM proto_ended_tickets ORDER BY actor,ticket",
        ]
        .iter()
        .flat_map(|sql| {
            let mut s = db.prepare(sql).unwrap();
            let n = s.column_count();
            s.query_map([], |r| {
                Ok(format!(
                    "{:?}",
                    (0..n)
                        .map(|i| r.get_ref(i).unwrap().to_owned())
                        .collect::<Vec<_>>()
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect::<Vec<_>>()
        })
        .collect()
    }
    fn renew(
        &self,
        expected: &Value,
        signed: &Value,
        grants: &[RetainedGrant],
        clock: impl Fn() -> Option<u64>,
    ) -> Result<(), AuthorityError> {
        let mut db = self.db();
        let mut tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let result = Authority::renew_retained_receiver_in(
            &mut tx,
            self.hub.public(),
            self.device.public(),
            self.hub.public(),
            &self.target(),
            expected,
            signed,
            grants,
            clock,
        );
        // Even an erroneous caller committing after Err cannot retain partial writes.
        tx.commit().unwrap();
        result
    }
}

#[test]
fn expired_receiver_renews_atomically_and_authorizes_after_reopen() {
    let f = Fixture::new();
    let old = f.signed(1, 100);
    let new = f.signed(2, 300);
    assert!(
        f.authority()
            .authorize_delegation(
                f.hub.public(),
                f.device.public(),
                &f.target(),
                "hub.inbox",
                || Some(101),
                1
            )
            .is_err()
    );
    f.renew(&old, &new, &f.grants(), || Some(101)).unwrap();
    let a = f.authority();
    for mut g in f.grants() {
        g.grant.expires = 300;
        g.grant.generation = 2;
        a.authorize_scope(f.hub.public(), &f.scope(), &g.grant, Some(102))
            .unwrap();
        a.authorize_delegation(
            f.hub.public(),
            f.device.public(),
            &f.target(),
            &g.grant.method,
            || Some(102),
            2,
        )
        .unwrap();
    }
    let before = f.snapshot();
    assert!(f.renew(&old, &new, &f.grants(), || Some(102)).is_err());
    assert_eq!(f.snapshot(), before, "stale retry has no effects");
}

#[test]
fn revocations_missing_rows_and_tombstones_never_revive() {
    for sql in [
        "UPDATE proto_grants SET expires='0' WHERE method='manage.step'",
        "UPDATE proto_scopes SET expires='0' WHERE method='manage.step'",
        "DELETE FROM proto_scopes WHERE method='manage.step'",
        "INSERT INTO proto_ended_tickets SELECT actor,ticket FROM proto_scopes LIMIT 1",
        "UPDATE proto_delegations SET active=0",
        "DELETE FROM proto_delegations",
        "DELETE FROM proto_peers",
        "DELETE FROM proto_grants WHERE method='manage.step'",
    ] {
        let f = Fixture::new();
        f.db().execute_batch(sql).unwrap();
        let before = f.snapshot();
        assert!(
            f.renew(&f.signed(1, 100), &f.signed(2, 300), &f.grants(), || Some(
                101
            ))
            .is_err(),
            "{sql}"
        );
        assert_eq!(f.snapshot(), before, "{sql}");
    }
}

#[test]
fn exact_scope_predecessors_and_finite_intent_fail_closed() {
    for case in 0..15 {
        let f = Fixture::new();
        let mut grants = f.grants();
        let mut expected = f.signed(1, 100);
        let mut new = f.signed(2, 300);
        match case {
            0 => grants[2].scopes[0].scope.actor = format!("hub:{}", f.hub.public()),
            1 => grants[2].scopes[0].scope.ticket = None,
            2 => grants[2].grant.target = Some(format!("coglet:{}", f.hub.public())),
            3 => grants[2].grant.generation = 2,
            4 => grants[2].scopes[0].generation = 2,
            5 => grants[2].scopes[0].expires = 99,
            6 => grants[2].grant.generation = u64::MAX,
            7 => grants[2].scopes[0].generation = u64::MAX,
            8 => expected = f.signed(u64::MAX, 100),
            9 => new = f.signed(1, 300),
            10 => new = f.signed(2, 100),
            11 => {
                let mut statement = new["statement"].clone();
                statement["methods"] =
                    json!(["hub.inbox", "manage.pause", "manage.step", "hub.stop"]);
                new = f.sign(statement);
            }
            12 => {
                grants.pop();
            }
            13 => grants[2].scopes.clear(),
            14 => new["signature"] = json!("00".repeat(64)),
            _ => unreachable!(),
        }
        let before = f.snapshot();
        assert!(
            f.renew(&expected, &new, &grants, || Some(101)).is_err(),
            "case {case}"
        );
        assert_eq!(f.snapshot(), before, "case {case}");
    }
    let f = Fixture::new();
    let before = f.snapshot();
    assert!(
        f.renew(&f.signed(1, 100), &f.signed(2, 300), &f.grants(), || None)
            .is_err()
    );
    assert_eq!(f.snapshot(), before);
    let calls = std::cell::Cell::new(0);
    assert!(
        f.renew(&f.signed(1, 100), &f.signed(2, 300), &f.grants(), || {
            calls.set(calls.get() + 1);
            if calls.get() == 1 { Some(101) } else { None }
        })
        .is_err()
    );
    assert_eq!(
        f.snapshot(),
        before,
        "clock loss at final check rolls all writes back"
    );
}

#[test]
fn sql_failure_and_outer_rollback_preserve_all_layers() {
    let f = Fixture::new();
    f.db().execute_batch("CREATE TRIGGER refuse_renewal BEFORE UPDATE ON proto_delegations BEGIN SELECT RAISE(ABORT,'test'); END").unwrap();
    let before = f.snapshot();
    assert!(
        f.renew(&f.signed(1, 100), &f.signed(2, 300), &f.grants(), || Some(
            101
        ))
        .is_err()
    );
    assert_eq!(f.snapshot(), before);
    f.db().execute_batch("DROP TRIGGER refuse_renewal").unwrap();
    let mut db = f.db();
    let mut tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    Authority::renew_retained_receiver_in(
        &mut tx,
        f.hub.public(),
        f.device.public(),
        f.hub.public(),
        &f.target(),
        &f.signed(1, 100),
        &f.signed(2, 300),
        &f.grants(),
        || Some(101),
    )
    .unwrap();
    tx.rollback().unwrap();
    assert_eq!(f.snapshot(), before);
}
