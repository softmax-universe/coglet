use coglet_hub::{
    Store,
    memory_boundary::{AccessGrant, Intent, Purpose, SourceBinding, Witness},
};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    signing,
};
use iroh::SecretKey;
use serde_json::json;
use std::time::Duration;

#[path = "../memory_boundary/actor_session.rs"]
mod actor_session;
#[path = "../memory_boundary/completed_history.rs"]
mod completed_history;
#[path = "../memory_boundary/leak_canaries.rs"]
mod leak_canaries;
#[path = "../memory_boundary/replay_capsules.rs"]
mod replay_capsules;

#[test]
fn memory_production_materialization_exact_records_and_late_expiry() {
    use coglet_hub::memory_boundary::Record;
    let mut f = Fixture::new();
    f.configured();
    let intent = f.intent();
    let record = Record {
        id: "synthetic-record".into(),
        revision: u64::MAX,
        source: f.source.clone(),
        text_digest: "12".repeat(32),
    };
    f.store
        .memory_retain_record(&f.witness, &Purpose::Query, &record, Some(11))
        .unwrap();
    f.store.memory_admit(&f.witness, &intent, Some(11)).unwrap();
    let output = f
        .store
        .memory_materialize(
            &f.witness,
            &intent,
            std::slice::from_ref(&record),
            || Some(12),
            || Ok("synthetic output"),
        )
        .unwrap();
    assert_eq!(output, "synthetic output");
    let mut foreign = record.clone();
    foreign.text_digest = "13".repeat(32);
    let calls = std::cell::Cell::new(0);
    assert!(
        f.store
            .memory_materialize(
                &f.witness,
                &intent,
                &[foreign],
                || Some(13),
                || {
                    calls.set(calls.get() + 1);
                    Ok(())
                }
            )
            .is_err()
    );
    assert_eq!(
        calls.get(),
        0,
        "foreign metadata must fail before materialization"
    );
    let now = std::cell::Cell::new(14);
    assert!(
        f.store
            .memory_materialize(
                &f.witness,
                &intent,
                &[record],
                || Some(now.get()),
                || {
                    now.set(100);
                    Ok("must not escape")
                }
            )
            .is_err()
    );
    let db = rusqlite::Connection::open(f.root.path().join("kernel.db")).unwrap();
    assert!(
        db.execute(
            "INSERT OR REPLACE INTO scoped_memory_records SELECT * FROM scoped_memory_records",
            []
        )
        .is_err()
    );
    f.store.memory_fence_source(&f.source).unwrap();
    assert!(
        f.store
            .memory_publication(&f.witness, &intent, Some(15))
            .is_err()
    );
}

#[tokio::test]
async fn memory_production_pending_publication_revoke_and_reopen() {
    use std::future::Future;
    let mut f = Fixture::new();
    f.configured();
    let intent = f.intent();
    f.store.memory_admit(&f.witness, &intent, Some(11)).unwrap();
    let mut other = f.second();
    let (release, wait) = tokio::sync::oneshot::channel();
    let mut publication = Box::pin(async {
        wait.await.unwrap();
        f.store.memory_publication(&f.witness, &intent, Some(13))
    });
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(
        publication.as_mut().poll(&mut cx).is_pending(),
        "publication demonstrably waiting before revoke"
    );
    other
        .memory_revoke_grant(&f.access, u64::MAX - 3, Some(12))
        .unwrap();
    release.send(()).unwrap();
    assert!(publication.await.is_err());
    let mut reopened = f.second();
    assert!(
        reopened
            .memory_publication(&f.witness, &intent, Some(14))
            .is_err()
    );
}

#[test]
fn memory_production_authority_storage_is_retryable_and_scope_exact() {
    let mut f = Fixture::new();
    f.configured();
    let intent = f.intent();
    let actor = f.witness.scope.actor.clone();
    f.witness.scope.actor = format!("hub:{}", iroh::SecretKey::generate().public());
    assert!(f.store.memory_admit(&f.witness, &intent, Some(11)).is_err());
    f.witness.scope.actor = actor;
    let db = rusqlite::Connection::open(f.root.path().join("kernel.db")).unwrap();
    db.execute_batch("ALTER TABLE proto_scopes RENAME TO unavailable_scopes")
        .unwrap();
    assert!(matches!(
        f.store.memory_admit(&f.witness, &intent, Some(11)),
        Err(coglet_hub::Error::Authority(
            coglet_proto::authority::AuthorityError::Storage
        ))
    ));
    assert_eq!(
        db.query_row("SELECT count(*) FROM scoped_memory_intents", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    db.execute_batch("ALTER TABLE unavailable_scopes RENAME TO proto_scopes")
        .unwrap();
    f.store.memory_admit(&f.witness, &intent, Some(11)).unwrap();
}

struct Fixture {
    root: std::sync::Arc<tempfile::TempDir>,
    store: Store,
    witness: Witness,
    source: SourceBinding,
    access: AccessGrant,
}
impl Fixture {
    fn new() -> Self {
        Self::at(std::sync::Arc::new(tempfile::tempdir().unwrap()))
    }
    fn at(root: std::sync::Arc<tempfile::TempDir>) -> Self {
        let path = root.path().join("kernel.db");
        let store = Store::open(&path).unwrap();
        let authority = Authority::open(&path).unwrap();
        let owner = SecretKey::generate();
        let hub = SecretKey::generate().public();
        let device = SecretKey::generate().public();
        let target = format!("coglet:{}", owner.public());
        let scope = Scope {
            actor: format!("hub:{hub}"),
            ticket: None,
        };
        let grant = Grant {
            method: "hub.inbox".into(),
            target: Some(target.clone()),
            generation: u64::MAX - 1,
            expires: u64::MAX,
        };
        authority.open_window(Duration::from_secs(60)).unwrap();
        let invite = authority
            .issue_invite(hub, Duration::from_secs(60), vec![grant.clone()])
            .unwrap();
        authority.enroll(hub, Some(&invite)).unwrap();
        authority.provision_scope(hub, &scope, &grant).unwrap();
        let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),"device":device.to_string(),"generation":u64::MAX-2,"expires":u64::MAX,"methods":["hub.inbox"]});
        let signature = owner.sign(&signing::preimage("delegation", &statement).unwrap());
        authority.accept_delegation(hub,device,&target,&json!({"statement":statement,"signer":owner.public().to_string(),"signature":hex::encode(signature.to_bytes())}),||Some(10)).unwrap();
        let source = SourceBinding {
            source: "synthetic-source".into(),
            target: target.clone(),
            owner: "synthetic-owner".into(),
            scope: "household".into(),
            generation: u64::MAX - 3,
        };
        let access = AccessGrant {
            source: source.clone(),
            actor: scope.actor.clone(),
            purpose: Purpose::Query,
            generation: u64::MAX - 4,
            expires_unix_s: u64::MAX - 1,
        };
        Self {
            root,
            store,
            witness: Witness {
                hub,
                device,
                target,
                scope,
                grant,
                delegation_generation: u64::MAX - 2,
            },
            source,
            access,
        }
    }
    fn configured(&mut self) {
        self.configured_at(10);
    }
    fn configured_at(&mut self, now: u64) {
        self.store.memory_bind_source(&self.source).unwrap();
        self.store
            .memory_provision_grant(&self.access, Some(now))
            .unwrap();
        self.store
            .memory_append_dependencies(
                &self.witness,
                &Purpose::Query,
                std::slice::from_ref(&self.source),
                Some(now),
            )
            .unwrap();
    }
    fn second(&self) -> Store {
        Store::open(self.root.path().join("kernel.db")).unwrap()
    }
    fn intent(&self) -> Intent {
        Intent {
            id: "ab".repeat(16),
            command_digest: "cd".repeat(32),
            corpus_revision: "ef".repeat(32),
            deadline_unix_s: 100,
            purpose: Purpose::Query,
        }
    }
}
#[test]
fn memory_production_full_uint64_admission_publication_reopen_and_clock() {
    let mut f = Fixture::new();
    f.configured();
    let intent = f.intent();
    f.store.memory_admit(&f.witness, &intent, Some(11)).unwrap();
    f.store.memory_admit(&f.witness, &intent, Some(12)).unwrap();
    let mut s = f.second();
    s.memory_publication(&f.witness, &intent, Some(20)).unwrap();
    assert!(s.memory_publication(&f.witness, &intent, Some(19)).is_err());
    assert!(s.memory_publication(&f.witness, &intent, None).is_err());
    assert!(
        s.memory_publication(&f.witness, &intent, Some(100))
            .is_err()
    );
    let db = rusqlite::Connection::open(f.root.path().join("kernel.db")).unwrap();
    let value: String = db
        .query_row("SELECT generation FROM scoped_memory_sources", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(value, (u64::MAX - 3).to_string());
    let mut large = intent.clone();
    large.id = "ae".repeat(16);
    large.deadline_unix_s = u64::MAX - 1;
    s.memory_admit(&f.witness, &large, Some(u64::MAX - 4))
        .unwrap();
    s.memory_publication(&f.witness, &large, Some(u64::MAX - 3))
        .unwrap();
    let mut reopened = f.second();
    assert!(
        reopened
            .memory_publication(&f.witness, &large, Some(u64::MAX - 4))
            .is_err()
    );
    let high: String = db
        .query_row("SELECT high FROM scoped_memory_clock", [], |r| r.get(0))
        .unwrap();
    assert_eq!(high, (u64::MAX - 3).to_string());
}
#[test]
fn memory_production_independent_revoke_replacement_and_purpose() {
    let mut f = Fixture::new();
    f.configured();
    let intent = f.intent();
    f.store.memory_admit(&f.witness, &intent, Some(11)).unwrap();
    let mut other = f.second();
    let mut provider = intent.clone();
    provider.id = "ac".repeat(16);
    provider.purpose = Purpose::ProviderDisclosure {
        provider: "synthetic-provider".into(),
    };
    assert!(other.memory_admit(&f.witness, &provider, Some(12)).is_err());
    let mut provider_grant = f.access.clone();
    provider_grant.purpose = provider.purpose.clone();
    other
        .memory_provision_grant(&provider_grant, Some(12))
        .unwrap();
    other.memory_admit(&f.witness, &provider, Some(12)).unwrap();
    let mut wrong_provider = provider.clone();
    wrong_provider.id = "ad".repeat(16);
    wrong_provider.purpose = Purpose::ProviderDisclosure {
        provider: "other-provider".into(),
    };
    assert!(
        other
            .memory_admit(&f.witness, &wrong_provider, Some(12))
            .is_err()
    );
    other
        .memory_revoke_grant(&f.access, u64::MAX - 3, Some(12))
        .unwrap();
    assert!(
        f.store
            .memory_publication(&f.witness, &intent, Some(13))
            .is_err()
    );
    assert!(other.memory_provision_grant(&f.access, Some(13)).is_err());
    f.access.generation = u64::MAX - 2;
    other.memory_provision_grant(&f.access, Some(13)).unwrap();
    assert!(
        f.store
            .memory_publication(&f.witness, &intent, Some(14))
            .is_err(),
        "replacement cannot renew old intent"
    );
}
#[test]
fn memory_production_union_conflict_audit_rollback_and_immutable_replace() {
    let mut f = Fixture::new();
    f.configured();
    let mut record = coglet_hub::memory_boundary::Record {
        id: "record".into(),
        revision: 1,
        source: f.source.clone(),
        text_digest: "34".repeat(32),
    };
    f.store
        .memory_retain_record(&f.witness, &Purpose::Query, &record, Some(11))
        .unwrap();
    let intent = f.intent();
    f.store.memory_admit(&f.witness, &intent, Some(11)).unwrap();
    let mut changed = intent.clone();
    changed.deadline_unix_s += 1;
    assert!(
        f.store
            .memory_admit(&f.witness, &changed, Some(12))
            .is_err()
    );
    let mut foreign = f.source.clone();
    foreign.source = "foreign".into();
    foreign.owner = "foreign-owner".into();
    f.store.memory_bind_source(&foreign).unwrap();
    assert!(
        f.store
            .memory_append_dependencies(
                &f.witness,
                &Purpose::Query,
                std::slice::from_ref(&foreign),
                Some(12)
            )
            .is_err()
    );
    let mut g = f.access.clone();
    g.source = foreign.clone();
    f.store.memory_provision_grant(&g, Some(12)).unwrap();
    f.store
        .memory_append_dependencies(
            &f.witness,
            &Purpose::Query,
            std::slice::from_ref(&foreign),
            Some(12),
        )
        .unwrap();
    record.source = foreign;
    record.revision = 2;
    assert!(
        f.store
            .memory_retain_record(&f.witness, &Purpose::Query, &record, Some(12))
            .is_err(),
        "new revision cannot change original source/owner/scope"
    );
    assert!(
        f.store
            .memory_publication(&f.witness, &intent, Some(13))
            .is_err()
    );
    let db = rusqlite::Connection::open(f.root.path().join("kernel.db")).unwrap();
    for table in [
        "scoped_memory_sources",
        "scoped_memory_dependencies",
        "scoped_memory_intents",
        "scoped_memory_records",
        "scoped_memory_record_bindings",
        "scoped_memory_grant_history",
    ] {
        assert!(
            db.execute(
                &format!("INSERT OR REPLACE INTO {table} SELECT * FROM {table}"),
                []
            )
            .is_err(),
            "{table}"
        );
        assert!(
            db.execute(&format!("DELETE FROM {table}"), []).is_err(),
            "{table}"
        );
    }
    db.execute_batch("CREATE TRIGGER fail_memory_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
    let mut fresh = f.source.clone();
    fresh.source = "rollback".into();
    assert!(matches!(
        f.store.memory_bind_source(&fresh),
        Err(coglet_hub::Error::Storage(_))
    ));
    db.execute_batch("DROP TRIGGER fail_memory_audit").unwrap();
    f.store.memory_bind_source(&fresh).unwrap();
}
