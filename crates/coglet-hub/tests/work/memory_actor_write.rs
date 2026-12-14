//! ADR-0048 amendment: actor-authorized `memory_actor_write_admit` against a real
//! on-disk Store (independent connections) with real Authority enrollment and
//! delegation. Synthetic data only.
use coglet_hub::{
    Store,
    memory_boundary::{
        AccessGrant, ActorWrite, Intent, LocalWrite, Purpose, Record, RuntimePin, SourceBinding,
        Witness,
    },
};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    signing,
};
use iroh::SecretKey;
use serde_json::json;
use std::time::Duration;

struct Fixture {
    root: tempfile::TempDir,
    store: Store,
    witness: Witness,
    source: SourceBinding,
    write: AccessGrant,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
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
            generation: 5,
            expires: u64::MAX,
        };
        authority.open_window(Duration::from_secs(60)).unwrap();
        let invite = authority
            .issue_invite(hub, Duration::from_secs(60), vec![grant.clone()])
            .unwrap();
        authority.enroll(hub, Some(&invite)).unwrap();
        authority.provision_scope(hub, &scope, &grant).unwrap();
        let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),"device":device.to_string(),"generation":4,"expires":u64::MAX,"methods":["hub.inbox"]});
        let signature = owner.sign(&signing::preimage("delegation", &statement).unwrap());
        authority.accept_delegation(hub,device,&target,&json!({"statement":statement,"signer":owner.public().to_string(),"signature":hex::encode(signature.to_bytes())}),||Some(10)).unwrap();
        let source = SourceBinding {
            source: "face-memory".into(),
            target: target.clone(),
            owner: "person-a".into(),
            scope: "household".into(),
            generation: 7,
        };
        let write = AccessGrant {
            source: source.clone(),
            actor: scope.actor.clone(),
            purpose: Purpose::Write,
            generation: 3,
            expires_unix_s: 1_000,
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
                delegation_generation: 4,
            },
            source,
            write,
        }
    }
    fn configured(&mut self) {
        self.store.memory_bind_source(&self.source).unwrap();
        self.store
            .memory_provision_grant(&self.write, Some(10))
            .unwrap();
    }
    fn second(&self) -> Store {
        Store::open(self.root.path().join("kernel.db")).unwrap()
    }
    fn record(&self, id: &str, revision: u64) -> Record {
        Record {
            id: id.into(),
            revision,
            source: self.source.clone(),
            text_digest: "ab".repeat(32),
        }
    }
    fn req(&self, op: &str, id: &str, revision: u64, expected: Option<u64>) -> ActorWrite {
        ActorWrite {
            id: op.repeat(16),
            record: self.record(id, revision),
            expected_revision: expected,
            grant_generation: self.write.generation,
        }
    }
    fn db(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.root.path().join("kernel.db")).unwrap()
    }
    fn count(&self, table: &str) -> i64 {
        self.db()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }
    fn admit(
        &mut self,
        w: &ActorWrite,
        now: u64,
    ) -> coglet_hub::Result<coglet_hub::memory_boundary::WriteReceipt> {
        self.store
            .memory_actor_write_admit(&self.witness, w, Some(now))
    }
}
fn clone_witness(w: &Witness) -> Witness {
    Witness {
        hub: w.hub,
        device: w.device,
        target: w.target.clone(),
        scope: w.scope.clone(),
        grant: w.grant.clone(),
        delegation_generation: w.delegation_generation,
    }
}

#[test]
fn memory_actor_write_admits_receipts_audits_and_retries_identically() {
    let mut f = Fixture::new();
    f.configured();
    let req = f.req("a1", "note-1", 1, None);
    let receipt = f.admit(&req, 11).unwrap();
    assert_eq!(receipt.record, req.record);
    assert_eq!(receipt.actor, f.witness.scope.actor);
    assert_eq!(
        (
            receipt.grant_generation,
            receipt.grant_expires_unix_s,
            receipt.admitted_unix_s,
            receipt.delegation_generation
        ),
        (3, 1_000, 11, 4)
    );
    assert_eq!(receipt.digest.len(), 64);
    let audit = f.store.audit().unwrap();
    let last = audit.last().unwrap();
    assert_eq!(last["method"], "memory.write.actor.admit");
    assert_eq!(last["outcome"], "admitted");
    assert!(last.get("text_digest").is_none() && last.get("owner").is_none());
    assert_eq!(
        (
            f.count("scoped_memory_records"),
            f.count("scoped_memory_writes"),
            f.count("scoped_memory_dependencies")
        ),
        (1, 1, 1)
    );
    // Independent connection, later time: identical retry returns the ORIGINAL receipt.
    let mut other = f.second();
    let again = other
        .memory_actor_write_admit(&f.witness, &req, Some(500))
        .unwrap();
    assert_eq!(again, receipt, "original admission time/receipt retained");
    assert_eq!(f.count("scoped_memory_records"), 1);
    assert_eq!(
        f.store.audit().unwrap().last().unwrap()["outcome"],
        "retained"
    );
    assert!(
        f.db()
            .execute("DELETE FROM scoped_memory_writes", [])
            .is_err()
    );
    // Revision CAS: update with exact expected revision from another connection.
    let r2 = other
        .memory_actor_write_admit(&f.witness, &f.req("a2", "note-1", 2, Some(1)), Some(501))
        .unwrap();
    assert_eq!(r2.record.revision, 2);
    // Clock rollback denies even an otherwise valid new write.
    assert!(f.admit(&f.req("a3", "note-2", 1, None), 20).is_err());
    assert_eq!(f.count("scoped_memory_records"), 2);
}

#[test]
fn memory_actor_write_requires_write_purpose_and_write_grants_authorize_no_reads() {
    let mut f = Fixture::new();
    f.store.memory_bind_source(&f.source).unwrap();
    let req = f.req("b1", "note", 1, None);
    let mut query = f.write.clone();
    query.purpose = Purpose::Query;
    f.store.memory_provision_grant(&query, Some(10)).unwrap();
    assert!(
        f.admit(&req, 11).is_err(),
        "Query grant is not a write grant"
    );
    let mut provider = f.write.clone();
    provider.purpose = Purpose::ProviderDisclosure {
        provider: "p".into(),
    };
    f.store.memory_provision_grant(&provider, Some(10)).unwrap();
    assert!(
        f.admit(&req, 11).is_err(),
        "provider grant is not a write grant"
    );
    assert_eq!(f.count("scoped_memory_records"), 0);
    f.store.memory_provision_grant(&f.write, Some(10)).unwrap();
    f.admit(&req, 11).unwrap();
    // Write purpose is refused on every read/dependency/admission entry point.
    assert!(
        f.store
            .memory_append_dependencies(&f.witness, &Purpose::Write, &[], Some(12))
            .is_err()
    );
    assert!(
        f.store
            .memory_retain_record(&f.witness, &Purpose::Write, &f.record("note", 1), Some(12))
            .is_err()
    );
    let intent = Intent {
        id: "cd".repeat(16),
        command_digest: "ef".repeat(32),
        corpus_revision: "12".repeat(32),
        deadline_unix_s: 100,
        purpose: Purpose::Write,
    };
    assert!(f.store.memory_admit(&f.witness, &intent, Some(12)).is_err());
    assert!(
        f.store
            .memory_publication(&f.witness, &intent, Some(12))
            .is_err()
    );
    assert_eq!(f.count("scoped_memory_intents"), 0);
}

#[test]
fn memory_actor_write_rejects_foreign_scope_source_generation_and_actor() {
    let mut f = Fixture::new();
    f.configured();
    let ok = f.req("c1", "note", 1, None);
    for edit in 0..5u8 {
        let mut w = ok.clone();
        w.id = format!("{:02x}", edit + 1).repeat(16);
        match edit {
            0 => w.record.source.owner = "person-b".into(),
            1 => w.record.source.scope = "private".into(),
            2 => w.record.source.generation = 6,
            3 => w.record.source.target = format!("coglet:{}", SecretKey::generate().public()),
            _ => w.record.source.source = "other-source".into(),
        }
        assert!(f.admit(&w, 11).is_err(), "edit {edit}");
    }
    // A different actor without its own Write grant / enrollment.
    let mut other = clone_witness(&f.witness);
    other.scope.actor = format!("hub:{}", SecretKey::generate().public());
    assert!(
        f.store
            .memory_actor_write_admit(&other, &ok, Some(11))
            .is_err()
    );
    let mut stale_delegation = clone_witness(&f.witness);
    stale_delegation.delegation_generation = 99;
    assert!(
        f.store
            .memory_actor_write_admit(&stale_delegation, &ok, Some(11))
            .is_err()
    );
    for g in [2, 4] {
        let mut stale = ok.clone();
        stale.grant_generation = g;
        assert!(f.admit(&stale, 11).is_err(), "grant pin {g}");
    }
    for table in [
        "scoped_memory_records",
        "scoped_memory_writes",
        "scoped_memory_record_bindings",
        "scoped_memory_dependencies",
    ] {
        assert_eq!(f.count(table), 0, "{table}");
    }
    f.admit(&ok, 11).unwrap();
}

#[test]
fn memory_actor_write_rejects_wildcards_and_malformed_input() {
    let mut f = Fixture::new();
    f.configured();
    let ok = f.req("d1", "note", 1, None);
    for bad in ["*", "note*", "a/b", "", "a b"] {
        let mut w = ok.clone();
        w.record.id = bad.into();
        assert!(f.admit(&w, 11).is_err(), "id {bad:?}");
    }
    for bad in ["*", ""] {
        let mut w = ok.clone();
        w.record.source.owner = bad.into();
        assert!(f.admit(&w, 11).is_err(), "owner {bad:?}");
        let mut w = ok.clone();
        w.record.source.source = bad.into();
        assert!(f.admit(&w, 11).is_err(), "source {bad:?}");
        let mut w = ok.clone();
        w.id = bad.into();
        assert!(f.admit(&w, 11).is_err(), "op {bad:?}");
    }
    for edit in 0..4 {
        let mut w = ok.clone();
        match edit {
            0 => w.record.revision = 0,
            1 => w.expected_revision = Some(0),
            2 => w.grant_generation = 0,
            _ => w.record.text_digest = "zz".into(),
        }
        assert!(f.admit(&w, 11).is_err(), "edit {edit}");
    }
    // Wildcards cannot be provisioned as exact grants either.
    for edit in 0..3u64 {
        let mut g = f.write.clone();
        match edit {
            0 => g.actor = "*".into(),
            1 => g.source.owner = "*".into(),
            _ => g.source.scope = "*".into(),
        }
        g.generation = 10 + edit;
        assert!(f.store.memory_provision_grant(&g, Some(11)).is_err());
    }
    assert_eq!(f.count("scoped_memory_writes"), 0);
}

#[test]
fn memory_actor_write_denies_expired_revoked_fenced_and_clockless() {
    let mut f = Fixture::new();
    f.configured();
    let ok = f.req("e1", "note", 1, None);
    assert!(
        f.store
            .memory_actor_write_admit(&f.witness, &ok, None)
            .is_err()
    );
    assert!(f.admit(&ok, 1_000).is_err(), "expiry is exclusive");
    assert!(f.admit(&ok, 1_001).is_err());
    assert_eq!(f.count("scoped_memory_writes"), 0);

    let mut f = Fixture::new();
    f.configured();
    let first = f.req("e3", "note", 1, None);
    f.admit(&first, 11).unwrap();
    let mut other = f.second();
    other.memory_revoke_grant(&f.write, 4, Some(12)).unwrap();
    let next = f.req("e4", "note", 2, Some(1));
    assert!(f.admit(&next, 13).is_err());
    assert!(
        f.admit(&first, 13).is_err(),
        "original-ID retry cannot outlive revocation"
    );
    // Re-provisioning needs a strictly newer generation; the request must pin it.
    assert!(other.memory_provision_grant(&f.write, Some(13)).is_err());
    let mut renewed = f.write.clone();
    renewed.generation = 5;
    renewed.expires_unix_s = 2_000;
    other.memory_provision_grant(&renewed, Some(13)).unwrap();
    assert!(
        f.admit(&next, 14).is_err(),
        "pin 3 is stale after replacement"
    );
    assert!(
        f.admit(&first, 14).is_err(),
        "old request pinned generation 3"
    );
    let mut fresh = f.req("e5", "note", 2, Some(1));
    fresh.grant_generation = 5;
    f.admit(&fresh, 14).unwrap();
    f.store.memory_fence_source(&f.source).unwrap();
    assert!(f.admit(&fresh, 15).is_err(), "fenced source blocks retry");
    assert!(f.admit(&f.req("e6", "x", 1, None), 15).is_err());
}

#[test]
fn memory_actor_write_conflicting_id_reuse_and_revision_cas() {
    let mut f = Fixture::new();
    f.configured();
    let req = f.req("f1", "note", 1, None);
    f.admit(&req, 11).unwrap();
    let mut changed = req.clone();
    changed.record.text_digest = "cd".repeat(32);
    assert!(f.admit(&changed, 12).is_err());
    let mut other_record = req.clone();
    other_record.record.id = "other".into();
    assert!(f.admit(&other_record, 12).is_err());
    // Admin path cannot adopt the actor operation ID, nor vice versa.
    let mut q = f.write.clone();
    q.purpose = Purpose::Query;
    q.generation = 1;
    f.store.memory_provision_grant(&q, Some(12)).unwrap();
    let admin = LocalWrite {
        id: req.id.clone(),
        record: req.record.clone(),
        expected_revision: None,
    };
    assert!(
        f.store
            .memory_write_admit(&f.witness, &admin, Some(12))
            .is_err()
    );
    let admin2 = LocalWrite {
        id: "f2".repeat(16),
        record: f.record("adm", 1),
        expected_revision: None,
    };
    f.store
        .memory_write_admit(&f.witness, &admin2, Some(13))
        .unwrap();
    let mut clash = f.req("f2", "adm-2", 1, None);
    clash.id = admin2.id.clone();
    assert!(f.admit(&clash, 14).is_err());
    // CAS holds across both paths for one record ID.
    assert!(f.admit(&f.req("f3", "adm", 1, None), 14).is_err());
    f.admit(&f.req("f4", "adm", 2, Some(1)), 14).unwrap();
    for (op, rev, exp) in [
        ("a3", 1, None),
        ("a4", 2, None),
        ("a5", 2, Some(2)),
        ("a6", 3, Some(1)),
        ("a7", 3, Some(2)),
        ("a8", 1, Some(1)),
        ("a9", 5, Some(4)),
    ] {
        let w = f.req(op, "note", rev, exp);
        assert!(f.admit(&w, 15).is_err(), "{op}");
    }
    f.admit(&f.req("b2", "note", 2, Some(1)), 15).unwrap();
    // Record provenance is immutable: another bound source cannot take the ID.
    let mut second = f.source.clone();
    second.source = "second-source".into();
    f.store.memory_bind_source(&second).unwrap();
    let mut g = f.write.clone();
    g.source = second.clone();
    g.generation = 1;
    f.store.memory_provision_grant(&g, Some(16)).unwrap();
    let mut steal = f.req("b3", "note", 3, Some(2));
    steal.record.source = second;
    assert!(f.admit(&steal, 17).is_err());
}

#[test]
fn memory_actor_write_refuses_mixed_audience_target_and_runtime_custody() {
    let mut f = Fixture::new();
    f.configured();
    // A foreign-owner source is already in the target's readable union and the
    // actor holds only Query on it: the write fails and leaves no row.
    let mut foreign = f.source.clone();
    foreign.source = "foreign".into();
    foreign.owner = "person-b".into();
    f.store.memory_bind_source(&foreign).unwrap();
    let mut foreign_query = f.write.clone();
    foreign_query.source = foreign.clone();
    foreign_query.purpose = Purpose::Query;
    foreign_query.generation = 1;
    f.store
        .memory_provision_grant(&foreign_query, Some(10))
        .unwrap();
    f.store
        .memory_append_dependencies(
            &f.witness,
            &Purpose::Query,
            std::slice::from_ref(&foreign),
            Some(10),
        )
        .unwrap();
    let deps = f.count("scoped_memory_dependencies");
    assert!(f.admit(&f.req("c0", "note", 1, None), 11).is_err());
    assert_eq!(
        (
            f.count("scoped_memory_records"),
            f.count("scoped_memory_dependencies")
        ),
        (0, deps)
    );
    let mut foreign_write = foreign_query.clone();
    foreign_write.purpose = Purpose::Write;
    f.store
        .memory_provision_grant(&foreign_write, Some(11))
        .unwrap();
    f.admit(&f.req("c1", "note", 1, None), 12).unwrap();

    // Runtime custody (installed bytes pinned) refuses new writes.
    let mut f = Fixture::new();
    f.configured();
    let mut q = f.write.clone();
    q.purpose = Purpose::Query;
    q.generation = 1;
    f.store.memory_provision_grant(&q, Some(10)).unwrap();
    f.store
        .memory_append_dependencies(
            &f.witness,
            &Purpose::Query,
            std::slice::from_ref(&f.source),
            Some(10),
        )
        .unwrap();
    let intent = Intent {
        id: "ab".repeat(16),
        command_digest: "cd".repeat(32),
        corpus_revision: "ef".repeat(32),
        deadline_unix_s: 100,
        purpose: Purpose::Query,
    };
    f.store.memory_admit(&f.witness, &intent, Some(11)).unwrap();
    let pin = RuntimePin {
        configuration: "11".repeat(32),
        snapshot: "22".repeat(32),
        trace: "33".repeat(32),
    };
    f.store
        .memory_runtime_reserve(&f.witness, &intent, &pin, Some(12))
        .unwrap();
    assert!(f.admit(&f.req("c2", "note", 1, None), 13).is_err());
    assert_eq!(f.count("scoped_memory_records"), 0);
}

#[test]
fn memory_actor_write_is_atomic_under_audit_failure() {
    let mut f = Fixture::new();
    f.configured();
    let db = f.db();
    db.execute_batch("CREATE TRIGGER fail_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
    let req = f.req("d1", "note", 1, None);
    assert!(matches!(
        f.admit(&req, 11),
        Err(coglet_hub::Error::Storage(_))
    ));
    for table in [
        "scoped_memory_records",
        "scoped_memory_record_bindings",
        "scoped_memory_dependencies",
        "scoped_memory_writes",
    ] {
        assert_eq!(f.count(table), 0, "{table} rolled back");
    }
    let high: String = db
        .query_row("SELECT high FROM scoped_memory_clock", [], |r| r.get(0))
        .unwrap();
    assert_eq!(high, "10", "clock advance rolled back with the write");
    db.execute_batch("DROP TRIGGER fail_audit").unwrap();
    f.admit(&req, 11).unwrap();
}
