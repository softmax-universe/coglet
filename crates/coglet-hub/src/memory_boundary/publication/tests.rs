//! Memory/ledger writer composition only; not installed provider authority.
use super::*;
use coglet_proto::signing;
use iroh::SecretKey;
use std::time::Duration;

fn fixture() -> (tempfile::TempDir, Store, Witness, Intent) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("kernel.db");
    let mut store = Store::open(&path).unwrap();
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
        generation: 1,
        expires: 1000,
    };
    authority.open_window(Duration::from_secs(60)).unwrap();
    let invite = authority
        .issue_invite(hub, Duration::from_secs(60), vec![grant.clone()])
        .unwrap();
    authority.enroll(hub, Some(&invite)).unwrap();
    authority.provision_scope(hub, &scope, &grant).unwrap();
    let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),"device":device.to_string(),"generation":1,"expires":1000,"methods":["hub.inbox"]});
    let signature = owner.sign(&signing::preimage("delegation", &statement).unwrap());
    authority.accept_delegation(hub,device,&target,&json!({"statement":statement,"signer":owner.public().to_string(),"signature":hex::encode(signature.to_bytes())}),||Some(10)).unwrap();
    let w = Witness {
        hub,
        device,
        target,
        scope,
        grant,
        delegation_generation: 1,
    };
    let source = SourceBinding {
        source: "synthetic".into(),
        target: w.target.clone(),
        owner: "synthetic".into(),
        scope: "synthetic".into(),
        generation: 1,
    };
    let access = AccessGrant {
        source: source.clone(),
        actor: w.scope.actor.clone(),
        purpose: Purpose::Query,
        generation: 1,
        expires_unix_s: 1000,
    };
    store.memory_bind_source(&source).unwrap();
    store.memory_provision_grant(&access, Some(10)).unwrap();
    store
        .memory_append_dependencies(&w, &Purpose::Query, &[source], Some(10))
        .unwrap();
    let i = Intent {
        id: "ab".repeat(16),
        command_digest: "cd".repeat(32),
        corpus_revision: "ef".repeat(32),
        deadline_unix_s: 100,
        purpose: Purpose::Query,
    };
    store.memory_admit(&w, &i, Some(11)).unwrap();
    (root, store, w, i)
}

#[test]
fn memory_poll_actual_commit_failure_is_typed_uncertain_and_retains_original() {
    let (_root, mut s, w, i) = fixture();
    // Force a REAL commit-time failure, not an insert/audit-time error. The audit
    // trigger inserts a valid deferred FK row whose missing parent is checked
    // only at COMMIT. Test-local schema; no production hooks or weakened fsync.
    s.db.execute_batch("PRAGMA foreign_keys=ON;
        CREATE TABLE injected_parent(id INTEGER PRIMARY KEY);
        CREATE TABLE injected_child(parent INTEGER REFERENCES injected_parent(id) DEFERRABLE INITIALLY DEFERRED);
        CREATE TRIGGER injected_commit AFTER INSERT ON audit BEGIN INSERT INTO injected_child VALUES(7); END;").unwrap();
    let count = std::cell::Cell::new(0);
    let result = s.memory_poll_publication(&w, &i, || Some(12), || count.set(count.get() + 1));
    let Err(PollError::Uncertain(Error::Storage(rusqlite::Error::SqliteFailure(code, _)))) = result
    else {
        panic!("must preserve exact uncertain commit error: {result:?}");
    };
    assert_eq!(
        code.extended_code,
        rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY
    );
    assert_eq!(count.get(), 1);
    assert_eq!(
        s.db.query_row("SELECT count(*) FROM injected_child", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        s.db.query_row("SELECT high FROM scoped_memory_clock", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "11"
    );
    assert_eq!(
        s.db.query_row("SELECT count(*) FROM scoped_memory_intents", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert!(
        s.db.is_autocommit(),
        "failed commit releases the writer via rollback"
    );
}

#[test]
fn memory_publication_core_composes_with_claim_and_settlement_in_same_writer() {
    use coglet_llm::{
        Call, Completion,
        transaction::{self, Claim},
    };
    let (root, mut s, w, i) = fixture();
    let call = Call {
        coglet: w.target.clone(),
        provider: "synthetic-provider".into(),
        ceiling: 10,
        request: json!({"id":"ac".repeat(16),"correlation_id":i.id,"capability":"llm.complete","model":"small","input":{"prompt":"synthetic component, not private provider execution"}}),
    };
    let mut tx =
        s.db.transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
    transaction::initialize(&mut tx).unwrap();
    transaction::set_budget(&mut tx, &call.coglet, 30).unwrap();
    tx.commit().unwrap();
    let other = Connection::open(root.path().join("kernel.db")).unwrap();
    let mut tx =
        s.db.transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
    authorize_in(&tx, &w, &i, Some(12)).unwrap();
    assert_eq!(
        transaction::claim(&mut tx, &call, 12000, |_| Ok(())).unwrap(),
        Claim::NewlyClaimed
    );
    assert_eq!(
        other
            .query_row("SELECT count(*) FROM requests", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0,
        "core did not commit before caller's joint claim"
    );
    tx.rollback().unwrap();
    assert_eq!(
        other
            .query_row("SELECT high FROM scoped_memory_clock", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "11"
    );
    let mut tx =
        s.db.transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
    authorize_in(&tx, &w, &i, Some(13)).unwrap();
    assert_eq!(
        transaction::claim(&mut tx, &call, 13000, |_| Ok(())).unwrap(),
        Claim::NewlyClaimed
    );
    tx.commit().unwrap();
    let completion = Completion {
        reply: json!({"request_id":call.request["id"],"status":"succeeded","output":{"text":"synthetic receipt"}}),
        cost: 7,
    };
    let mut tx =
        s.db.transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
    authorize_in(&tx, &w, &i, Some(14)).unwrap();
    transaction::settle(&mut tx, &call, &completion, |_| Ok(())).unwrap();
    assert_eq!(
        other
            .query_row("SELECT state FROM requests", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "uncertain"
    );
    tx.commit().unwrap();
    assert_eq!(
        other
            .query_row("SELECT state FROM requests", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "terminal"
    );
    assert_eq!(
        other
            .query_row("SELECT spent,reserved FROM accounts", [], |r| Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?
            )))
            .unwrap(),
        (7, 0)
    );
    // NO provider IO, Session/Work/runtime join or installed private claim here.
}
