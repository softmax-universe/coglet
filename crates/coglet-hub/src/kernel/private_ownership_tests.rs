//! Foundation tests for the default-off ADR-0038 router ownership store.
//! These are PARTIAL component tests: saga uses real runtime local APIs;
//! wire_saga adds current authenticated manage paths across that saga.
//! The saga acceptance submodule adds the local CAS/atomicity aggregate.
//! The complete seven-case and paired wire qualification remains incomplete;
//! these tests do not qualify H-private.
use super::private_ownership::TransferRequest;
use super::*;
use coglet_proto::private_ownership::{Ack, Preparation};
use iroh::SecretKey;
use rusqlite::Connection;

const SECRET: &str = "secret-utterance-payload";

#[path = "private_delivery_tests.rs"]
mod delivery;
#[path = "private_saga_tests.rs"]
mod saga;
#[path = "private_saga_wire_tests.rs"]
mod wire_saga;

fn observation_request(n: u64, target: &SecretKey, device: &SecretKey) -> crate::operator::Request {
    crate::operator::Request::parse(
        &serde_json::to_vec(&json!({
            "version":"local-2", "operation_id":id(n), "timeout_ms":100,
            "op":"manage.tail_log", "params":{"device":device.public().to_string(),
            "target":cog(target), "tail":{"from_offset":0}}
        }))
        .unwrap(),
    )
    .unwrap()
}
fn observation_basis() -> crate::operator::private::ObservationBasis {
    crate::operator::private::ObservationBasis {
        actor: cog(&key(20)),
        grant_generation: 1,
        delegation_generation: 1,
        policy_sha256: "44".repeat(32),
        monotonic_epoch: "55".repeat(16),
    }
}
fn admit_observation(store: &mut Store, request: &crate::operator::Request) {
    store
        .attach_admit(
            crate::operator::PeerIdentity {
                uid: 7,
                gid: None,
                pid: None,
            },
            request,
            &observation_basis(),
            1000,
            u64::MAX,
        )
        .unwrap();
}
fn observation_result() -> Value {
    json!({"hex":hex::encode(SECRET), "next_offset":SECRET.len()})
}

#[tokio::test]
async fn ownership_operator_results_retire_both_targets_and_survive_reopen() {
    let fx = Fx::new();
    let k = fx.ready().await;
    let mut store = fx.store();
    let old = observation_request(101, &fx.a, &fx.dev_a);
    let new = observation_request(102, &fx.b, &fx.dev_b);
    let pending = observation_request(103, &fx.a, &fx.dev_a);
    let unrelated = observation_request(104, &key(30), &fx.dev_a);
    // Even results retained under a predecessor device belong to this target.
    let historical = observation_request(105, &fx.b, &key(31));
    for r in [&old, &new, &unrelated, &historical] {
        admit_observation(&mut store, r);
        store.attach_commit(7, r, observation_result()).unwrap();
        assert_eq!(
            store.attach_retrieve(7, r).unwrap()["result"],
            observation_result()
        );
    }
    admit_observation(&mut store, &pending);
    let raw = fx.raw();
    let permanent: Vec<(Vec<u8>, String)> = raw
        .prepare("SELECT intent,response FROM operator_operations ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap();
    let prep = k
        .prepare_private_transfer(
            "admin",
            fx.req(201, &fx.a, 1, &fx.b, &["speech.start"]),
            &fx.hub,
        )
        .await
        .unwrap();
    for r in [&old, &new, &pending, &historical] {
        assert!(matches!(store.attach_retrieve(7, r), Err(Error::Denied)));
    }
    assert!(matches!(
        store.attach_commit(7, &pending, observation_result()),
        Err(Error::Denied)
    ));
    assert_eq!(
        count(
            &raw,
            "SELECT count(*) FROM operator_private WHERE state='purged' AND payload IS NULL AND reserved=0"
        ),
        4
    );
    for (n, target, device) in [(106, &fx.a, &fx.dev_a), (107, &fx.b, &fx.dev_b)] {
        let r = observation_request(n, target, device);
        assert!(matches!(
            store.attach_admit(
                crate::operator::PeerIdentity {
                    uid: 7,
                    gid: None,
                    pid: None
                },
                &r,
                &observation_basis(),
                1000,
                u64::MAX
            ),
            Err(Error::Denied)
        ));
    }
    assert_eq!(count(&raw, "SELECT count(*) FROM operator_operations"), 5);
    assert_eq!(
        store.attach_retrieve(7, &unrelated).unwrap()["result"],
        observation_result()
    );
    // Independent reopen while prepared keeps both the purge and durable fence.
    drop(store);
    let reopened = fx.store();
    for r in [&old, &new, &pending, &historical] {
        assert!(reopened.attach_retrieve(7, r).is_err());
    }
    assert!(reopened.private_policy(&fx.source).unwrap().unwrap().fenced);
    drop(reopened);
    let acks = fx.acks(&prep);
    k.commit_private_transfer("admin", &id(201), &acks, &fx.hub)
        .await
        .unwrap();
    let mut reopened = fx.store();
    for r in [&old, &new, &pending, &historical] {
        assert!(reopened.attach_retrieve(7, r).is_err());
    }
    assert!(
        reopened
            .attach_commit(7, &pending, observation_result())
            .is_err()
    );
    let after: Vec<(Vec<u8>, String)> = raw
        .prepare("SELECT intent,response FROM operator_operations ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap();
    assert_eq!(
        after, permanent,
        "purge must not rewrite permanent intent or receipts"
    );
    assert_eq!(
        count(
            &raw,
            "SELECT count(*) FROM private_transfer WHERE state='committed' AND ack_digests IS NOT NULL"
        ),
        1
    );
    // Terminal retries must not retire freshly admitted observations.
    let fresh = observation_request(108, &fx.b, &fx.dev_b);
    admit_observation(&mut reopened, &fresh);
    reopened
        .attach_commit(7, &fresh, observation_result())
        .unwrap();
    k.commit_private_transfer("admin", &id(201), &acks, &fx.hub)
        .await
        .unwrap();
    assert_eq!(
        fx.store().attach_retrieve(7, &fresh).unwrap()["result"],
        observation_result()
    );
    assert_eq!(
        fx.store().attach_retrieve(7, &unrelated).unwrap()["result"],
        observation_result()
    );
}

#[tokio::test]
async fn ownership_operator_purge_audit_failure_rolls_back_prepare() {
    let fx = Fx::new();
    let k = fx.ready().await;
    let mut store = fx.store();
    let old = observation_request(111, &fx.a, &fx.dev_a);
    let new = observation_request(112, &fx.b, &fx.dev_b);
    let pending = observation_request(113, &fx.b, &fx.dev_b);
    for r in [&old, &new] {
        admit_observation(&mut store, r);
        store.attach_commit(7, r, observation_result()).unwrap();
    }
    admit_observation(&mut store, &pending);
    let raw = fx.raw();
    let audits = count(&raw, "SELECT count(*) FROM audit");
    // Fail AFTER both purges and insertion/fencing, not just before mutation.
    raw.execute_batch("CREATE TRIGGER fail_transfer_audit BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.phase')='prepared' BEGIN SELECT RAISE(ABORT,'audit unavailable'); END;").unwrap();
    assert!(
        k.prepare_private_transfer(
            "admin",
            fx.req(202, &fx.a, 1, &fx.b, &["speech.start"]),
            &fx.hub
        )
        .await
        .is_err()
    );
    assert!(!store.private_policy(&fx.source).unwrap().unwrap().fenced);
    assert_eq!(count(&raw, "SELECT count(*) FROM private_transfer"), 0);
    assert_eq!(count(&raw, "SELECT count(*) FROM audit"), audits);
    assert_eq!(
        count(
            &raw,
            "SELECT count(*) FROM operator_private WHERE state='purged'"
        ),
        0
    );
    for r in [&old, &new] {
        assert_eq!(
            store.attach_retrieve(7, r).unwrap()["result"],
            observation_result()
        );
    }
    // Reservation was rolled back too: a real late completion still succeeds.
    store
        .attach_commit(7, &pending, observation_result())
        .unwrap();
    assert_eq!(
        fx.store().attach_retrieve(7, &pending).unwrap()["result"],
        observation_result()
    );
}

#[tokio::test]
async fn ownership_operator_legacy_preparation_gates_and_first_commit_purges_atomically() {
    let fx = Fx::new();
    let k = fx.ready().await;
    let mut store = fx.store();
    let old = observation_request(121, &fx.a, &fx.dev_a);
    let new = observation_request(122, &fx.b, &fx.dev_b);
    let pending = observation_request(123, &fx.b, &fx.dev_b);
    for r in [&old, &new] {
        admit_observation(&mut store, r);
        store.attach_commit(7, r, observation_result()).unwrap();
    }
    admit_observation(&mut store, &pending);
    let raw = fx.raw();
    let retained: Vec<(String, i64, Option<String>, String)> = raw
        .prepare("SELECT id,reserved,payload,state FROM operator_private ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap();
    let prep = k
        .prepare_private_transfer(
            "admin",
            fx.req(203, &fx.a, 1, &fx.b, &["speech.start"]),
            &fx.hub,
        )
        .await
        .unwrap();
    // Model an independently reopened PRE-FIX prepared database: the genuine
    // attach API created these payloads/reservations, but old prepare retained
    // them. This isolates the new gates from prepare's eager purge.
    for (id, reserved, payload, state) in &retained {
        raw.execute(
            "UPDATE operator_private SET reserved=?2,payload=?3,state=?4 WHERE uid=7 AND id=?1",
            params![id, reserved, payload, state],
        )
        .unwrap();
    }
    drop(store);
    let mut reopened = fx.store();
    for r in [&old, &new, &pending] {
        assert!(matches!(reopened.attach_retrieve(7, r), Err(Error::Denied)));
    }
    assert!(matches!(
        reopened.attach_commit(7, &pending, observation_result()),
        Err(Error::Denied)
    ));
    assert_eq!(
        count(
            &raw,
            "SELECT count(*) FROM operator_private WHERE state='committed'"
        ),
        2
    );
    assert_eq!(
        count(
            &raw,
            "SELECT count(*) FROM operator_private WHERE state='reserved'"
        ),
        1
    );
    let audits = count(&raw, "SELECT count(*) FROM audit");
    raw.execute_batch("CREATE TRIGGER fail_commit_audit BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.phase')='committed' BEGIN SELECT RAISE(ABORT,'audit unavailable'); END;").unwrap();
    let acks = fx.acks(&prep);
    assert!(
        k.commit_private_transfer("admin", &id(203), &acks, &fx.hub)
            .await
            .is_err()
    );
    assert_eq!(
        count(
            &raw,
            "SELECT count(*) FROM operator_private WHERE state='committed' AND payload IS NOT NULL"
        ),
        2
    );
    assert_eq!(
        count(
            &raw,
            "SELECT count(*) FROM operator_private WHERE state='reserved' AND reserved>0"
        ),
        1
    );
    assert_eq!(count(&raw, "SELECT count(*) FROM audit"), audits);
    assert!(reopened.private_policy(&fx.source).unwrap().unwrap().fenced);
    assert_eq!(
        count(
            &raw,
            "SELECT count(*) FROM private_transfer WHERE state='prepared' AND ack_digests IS NULL"
        ),
        1
    );
    raw.execute_batch("DROP TRIGGER fail_commit_audit").unwrap();
    k.commit_private_transfer("admin", &id(203), &acks, &fx.hub)
        .await
        .unwrap();
    assert_eq!(
        count(
            &raw,
            "SELECT count(*) FROM operator_private WHERE state='purged' AND payload IS NULL AND reserved=0"
        ),
        3
    );
    drop(reopened);
    let mut reopened = fx.store();
    for r in [&old, &new, &pending] {
        assert!(reopened.attach_retrieve(7, r).is_err());
    }
    assert!(
        reopened
            .attach_commit(7, &pending, observation_result())
            .is_err()
    );
}

#[test]
fn ownership_upgrade_withholds_unclassified_legacy_private_payloads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    let raw = Connection::open(&path).unwrap();
    raw.execute_batch("CREATE TABLE events(id INTEGER PRIMARY KEY AUTOINCREMENT,target TEXT NOT NULL,event TEXT NOT NULL)").unwrap();
    for event in [
        json!({"source":"private-source","kind":"speech.start","seq":1,"payload":SECRET})
            .to_string(),
        "not-json-private-data".to_owned(),
        json!({"source":"public-source","kind":"button.press","seq":2}).to_string(),
    ] {
        raw.execute(
            "INSERT INTO events(target,event) VALUES('target',?1)",
            [event],
        )
        .unwrap();
    }
    let mut store = Store::open(&path).unwrap();
    let public = store.event_deliveries("target").unwrap();
    assert_eq!(
        public.len(),
        1,
        "legacy private or unclassifiable rows must never become public"
    );
    assert_eq!(public[0].1["kind"], "button.press");
    store.ack_events("target", 3).unwrap();
    assert_eq!(
        count(&raw, "SELECT count(*) FROM events"),
        2,
        "legacy ack must not consume private rows"
    );
    drop(store);
    assert!(
        Store::open(&path)
            .unwrap()
            .pending_events("target")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn ownership_upgrade_repairs_partial_column_migration_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("partial.db");
    let raw = Connection::open(&path).unwrap();
    raw.execute_batch("CREATE TABLE events(id INTEGER PRIMARY KEY AUTOINCREMENT,target TEXT NOT NULL,event TEXT NOT NULL,private_source TEXT)").unwrap();
    drop(raw);
    let store = Store::open(&path).unwrap();
    assert_eq!(
        count(
            &store.db,
            "SELECT count(*) FROM pragma_table_info('events') WHERE name='private_epoch'"
        ),
        1
    );
}

struct Fx {
    dir: tempfile::TempDir,
    hub: SecretKey,
    source: String,
    a: SecretKey,
    b: SecretKey,
    dev_a: SecretKey,
    dev_b: SecretKey,
}
fn key(n: u8) -> SecretKey {
    SecretKey::from_bytes(&[n; 32])
}
fn id(n: u64) -> String {
    format!("{n:032x}")
}
fn cog(k: &SecretKey) -> String {
    format!("coglet:{}", k.public())
}
fn reg(hub: &SecretKey, k: &SecretKey, dev: &SecretKey, events: Vec<EventGrant>) -> Registration {
    let coglet = cog(k);
    let statement = json!({"purpose":"delegation","hub":hub.public().to_string(),"device":dev.public().to_string(),"coglet":coglet,"generation":1,"expires":1000,"methods":["hub.events"]});
    let sig = k.sign(&coglet_proto::signing::preimage("delegation", &statement).unwrap());
    Registration {
        coglet,
        device: dev.public().to_string(),
        grant_generation: 0,
        delegation: json!({"statement":statement,"signer":k.public().to_string(),"signature":hex::encode(sig.to_bytes())}),
        events,
        actions: vec![],
    }
}
impl Fx {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            hub: key(1),
            source: format!("surface:{}", key(9).public()),
            a: key(2),
            b: key(3),
            dev_a: key(4),
            dev_b: key(5),
        }
    }
    fn speech(&self, kinds: &[&str]) -> Vec<EventGrant> {
        kinds
            .iter()
            .map(|k| EventGrant {
                source: self.source.clone(),
                kind: (*k).into(),
            })
            .collect()
    }
    fn reg_a(&self) -> Registration {
        reg(
            &self.hub,
            &self.a,
            &self.dev_a,
            self.speech(&["speech.end", "speech.start"]),
        )
    }
    fn reg_b(&self) -> Registration {
        reg(&self.hub, &self.b, &self.dev_b, vec![])
    }
    fn open(&self) -> Kernel {
        Kernel::open(self.dir.path(), self.hub.public(), Arc::new(|| Some(1))).unwrap()
    }
    async fn ready(&self) -> Kernel {
        let k = self.open();
        k.register(self.reg_a()).await.unwrap();
        k.register(self.reg_b()).await.unwrap();
        k
    }
    fn raw(&self) -> Connection {
        Connection::open(self.dir.path().join("kernel.db")).unwrap()
    }
    fn store(&self) -> Store {
        Store::open(self.dir.path().join("kernel.db")).unwrap()
    }
    fn req(
        &self,
        n: u64,
        old: &SecretKey,
        epoch: u64,
        new: &SecretKey,
        kinds: &[&str],
    ) -> TransferRequest {
        TransferRequest {
            transfer_id: id(n),
            source: self.source.clone(),
            old_coglet: cog(old),
            expected_epoch: epoch,
            new_coglet: cog(new),
            event_kinds: kinds.iter().map(|k| (*k).into()).collect(),
        }
    }
    fn event(&self, kind: &str, seq: u64) -> Value {
        json!({"source":self.source,"kind":kind,"seq":seq,"payload":{"text":SECRET}})
    }
    fn acks(&self, prep: &Preparation) -> Vec<Ack> {
        vec![
            Ack::sign(prep, &self.dev_a).unwrap(),
            Ack::sign(prep, &self.dev_b).unwrap(),
        ]
    }
}
fn count(c: &Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}
fn holds_secret(c: &Connection) -> bool {
    let mut hit = false;
    for table_col in [("events", "event"), ("batches", "input")] {
        let mut q = c
            .prepare(&format!("SELECT {} FROM {}", table_col.1, table_col.0))
            .unwrap();
        let rows = q
            .query_map([], |r| r.get::<_, rusqlite::types::Value>(0))
            .unwrap();
        for v in rows {
            let bytes = match v.unwrap() {
                rusqlite::types::Value::Blob(b) => b,
                rusqlite::types::Value::Text(t) => t.into_bytes(),
                _ => vec![],
            };
            hit |= bytes.windows(SECRET.len()).any(|w| w == SECRET.as_bytes());
        }
    }
    hit
}

#[tokio::test]
async fn ownership_registration_establishes_and_adopts_exclusive_epoch_one() {
    let fx = Fx::new();
    let k = fx.ready().await;
    let p = k.private_policy(&fx.source).await.unwrap().unwrap();
    assert_eq!(
        (p.owner.as_str(), p.epoch, p.fenced),
        (cog(&fx.a).as_str(), 1, false)
    );
    assert_eq!(p.kinds, ["speech.end", "speech.start"]);
    // Another coglet cannot claim the exclusively owned source.
    let c = reg(&fx.hub, &key(6), &key(7), fx.speech(&["speech.start"]));
    assert!(matches!(k.register(c).await, Err(Error::Denied)));
    // Adoption is idempotent and never changes the overlay.
    assert_eq!(
        k.adopt_private_ownership("admin", &fx.source)
            .await
            .unwrap(),
        p
    );
    // Pre-existing registrations (raw registry rows) adopt only with ONE owner.
    let src2 = format!("surface:{}", key(10).public());
    let raw = fx.raw();
    for (n, who) in [(11u8, 12u8), (13, 14)] {
        let r = reg(
            &fx.hub,
            &key(n),
            &key(who),
            vec![EventGrant {
                source: src2.clone(),
                kind: "speech.start".into(),
            }],
        );
        raw.execute(
            "INSERT INTO registry VALUES(?1,?2)",
            params![r.coglet, serde_json::to_string(&r).unwrap()],
        )
        .unwrap();
        if n == 11 {
            let adopted = k.adopt_private_ownership("admin", &src2).await.unwrap();
            assert_eq!((adopted.owner, adopted.epoch), (cog(&key(11)), 1));
        }
    }
    let src3 = format!("surface:{}", key(15).public());
    for n in [16u8, 17] {
        let r = reg(
            &fx.hub,
            &key(n),
            &key(18),
            vec![EventGrant {
                source: src3.clone(),
                kind: "speech.start".into(),
            }],
        );
        raw.execute(
            "INSERT INTO registry VALUES(?1,?2)",
            params![r.coglet, serde_json::to_string(&r).unwrap()],
        )
        .unwrap();
    }
    assert!(matches!(
        k.adopt_private_ownership("admin", &src3).await,
        Err(Error::Denied)
    ));
    assert!(matches!(
        k.adopt_private_ownership("bad actor", &src3).await,
        Err(Error::Invalid)
    ));
    // Pending-only registrations are never adopted/activated.
    let src4 = format!("surface:{}", key(19).public());
    let r = reg(
        &fx.hub,
        &key(20),
        &key(21),
        vec![EventGrant {
            source: src4.clone(),
            kind: "speech.start".into(),
        }],
    );
    raw.execute(
        "INSERT INTO provisioning VALUES(?1,?2)",
        params![r.coglet, serde_json::to_string(&r).unwrap()],
    )
    .unwrap();
    assert!(k.adopt_private_ownership("admin", &src4).await.is_err());
}

#[tokio::test]
async fn ownership_prepare_cas_across_independent_connections_and_idempotency() {
    let fx = Fx::new();
    let k = fx.ready().await;
    let c = reg(&fx.hub, &key(6), &key(7), vec![]);
    k.register(c).await.unwrap();
    let (mut s1, mut s2) = (fx.store(), fx.store());
    let hub = fx.hub.public().to_string();
    let r1 = fx.req(1, &fx.a, 1, &fx.b, &["speech.start"]);
    let t1 = s1.private_prepare(&hub, "admin", &r1).unwrap();
    assert_eq!((t1.old_epoch, t1.new_epoch), (1, 2));
    // Competing writer on another connection loses; no second fence/journal row.
    let r2 = fx.req(2, &fx.a, 1, &key(6), &["speech.start"]);
    assert!(matches!(
        s2.private_prepare(&hub, "admin", &r2),
        Err(Error::Conflict(_))
    ));
    assert!(s2.private_policy(&fx.source).unwrap().unwrap().fenced);
    assert_eq!(count(&fx.raw(), "SELECT count(*) FROM private_transfer"), 1);
    // Identical retry from the other connection returns retained terms.
    assert_eq!(s2.private_prepare(&hub, "admin", &r1).unwrap(), t1);
    // Conflicting reuse of the id (other target, kinds, actor) conflicts.
    let mut other = r1.clone();
    other.new_coglet = cog(&key(6));
    assert!(matches!(
        s2.private_prepare(&hub, "admin", &other),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        s2.private_prepare(&hub, "someone-else", &r1),
        Err(Error::Conflict(_))
    ));
    // Fenced source: private admission fails on the OTHER connection.
    let e = [fx.event("speech.start", 1)];
    assert!(matches!(
        s2.admit_events("p", &cog(&fx.a), 0, &e),
        Err(Error::Denied)
    ));
    assert_eq!(
        count(
            &fx.raw(),
            "SELECT count(*) FROM audit WHERE json_extract(record,'$.phase')='prepared'"
        ),
        1
    );
}

#[tokio::test]
async fn ownership_prepare_refusals_leave_no_effects() {
    let fx = Fx::new();
    let k = fx.ready().await;
    let hub = fx.hub.public().to_string();
    let mut s = fx.store();
    let raw = fx.raw();
    let audits = count(&raw, "SELECT count(*) FROM audit");
    let bad: Vec<(TransferRequest, &str)> = vec![
        (fx.req(1, &fx.a, 7, &fx.b, &["speech.start"]), "stale epoch"),
        (fx.req(1, &fx.b, 1, &fx.a, &["speech.start"]), "stale owner"),
        (
            fx.req(1, &fx.a, 1, &fx.b, &["speech.start", "speech.end"]),
            "unsorted",
        ),
        (fx.req(1, &fx.a, 1, &fx.b, &["speech.other"]), "not subset"),
        (fx.req(1, &fx.a, 1, &fx.b, &[]), "empty"),
        (
            fx.req(1, &fx.a, 1, &key(30), &["speech.start"]),
            "unregistered new",
        ),
        (fx.req(1, &fx.a, 1, &fx.a, &["speech.start"]), "same coglet"),
        (
            TransferRequest {
                transfer_id: "AB".into(),
                ..fx.req(1, &fx.a, 1, &fx.b, &["speech.start"])
            },
            "bad id",
        ),
    ];
    for (req, why) in bad {
        assert!(s.private_prepare(&hub, "admin", &req).is_err(), "{why}");
    }
    assert!(
        s.private_prepare(
            &hub,
            "bad actor",
            &fx.req(1, &fx.a, 1, &fx.b, &["speech.start"])
        )
        .is_err()
    );
    // A pending provisioning for a participant blocks prepare.
    let pending = reg(&fx.hub, &fx.b, &fx.dev_b, vec![]);
    raw.execute(
        "INSERT INTO provisioning VALUES(?1,?2)",
        params![
            format!("{}-x", pending.coglet),
            serde_json::to_string(&pending).unwrap()
        ],
    )
    .unwrap();
    assert!(matches!(
        s.private_prepare(
            &hub,
            "admin",
            &fx.req(1, &fx.a, 1, &fx.b, &["speech.start"])
        ),
        Err(Error::Conflict(_))
    ));
    assert_eq!(count(&raw, "SELECT count(*) FROM private_transfer"), 0);
    assert_eq!(count(&raw, "SELECT count(*) FROM audit"), audits);
    assert!(!k.private_policy(&fx.source).await.unwrap().unwrap().fenced);
    // Epoch overflow refuses without effects.
    raw.execute("DELETE FROM provisioning", []).unwrap();
    raw.execute("UPDATE private_policy SET epoch='18446744073709551615'", [])
        .unwrap();
    let r = fx.req(1, &fx.a, u64::MAX, &fx.b, &["speech.start"]);
    assert!(matches!(
        s.private_prepare(&hub, "admin", &r),
        Err(Error::Full)
    ));
    assert!(!s.private_policy(&fx.source).unwrap().unwrap().fenced);
    // The epoch trigger refuses a lower epoch even by direct SQL.
    assert!(
        raw.execute("UPDATE private_policy SET epoch='2'", [])
            .is_err()
    );
}

#[tokio::test]
async fn ownership_commit_needs_every_ack_and_is_idempotent() {
    let fx = Fx::new();
    let k = fx.ready().await;
    let prep = k
        .prepare_private_transfer(
            "admin",
            fx.req(1, &fx.a, 1, &fx.b, &["speech.start"]),
            &fx.hub,
        )
        .await
        .unwrap();
    prep.verify(&fx.hub.public().to_string()).unwrap();
    // Retry returns identical bytes (deterministic re-sign).
    let again = k
        .prepare_private_transfer(
            "admin",
            fx.req(1, &fx.a, 1, &fx.b, &["speech.start"]),
            &fx.hub,
        )
        .await
        .unwrap();
    assert_eq!(prep.encode(), again.encode());
    let raw = fx.raw();
    let audits = count(&raw, "SELECT count(*) FROM audit");
    let [ack_a, ack_b]: [Ack; 2] = fx.acks(&prep).try_into().unwrap();
    // Missing participant, duplicate participant, forged (other terms) all refuse.
    assert!(
        k.commit_private_transfer("admin", &id(1), std::slice::from_ref(&ack_a), &fx.hub)
            .await
            .is_err()
    );
    assert!(
        k.commit_private_transfer("admin", &id(1), &[ack_a.clone(), ack_a.clone()], &fx.hub)
            .await
            .is_err()
    );
    let mut forged_terms = prep.terms();
    forged_terms.new_epoch = 9;
    let forged_prep = Preparation::sign(forged_terms, &fx.hub).unwrap();
    let forged = Ack::sign(&forged_prep, &fx.dev_b).unwrap();
    assert!(
        k.commit_private_transfer("admin", &id(1), &[ack_a.clone(), forged], &fx.hub)
            .await
            .is_err()
    );
    assert!(
        k.commit_private_transfer("admin", &id(404), &[ack_a.clone(), ack_b.clone()], &fx.hub)
            .await
            .is_err()
    );
    let p = k.private_policy(&fx.source).await.unwrap().unwrap();
    assert!((p.fenced, p.epoch, p.owner.as_str()) == (true, 1, cog(&fx.a).as_str()));
    assert_eq!(count(&raw, "SELECT count(*) FROM audit"), audits);
    // Full set commits once; retries return a certificate without a second audit.
    let c = k
        .commit_private_transfer("admin", &id(1), &[ack_a.clone(), ack_b.clone()], &fx.hub)
        .await
        .unwrap();
    c.verify(&fx.hub.public().to_string(), &prep).unwrap();
    assert_eq!(c.ack_digests().len(), 2);
    let c2 = k
        .commit_private_transfer("admin", &id(1), &[ack_b, ack_a], &fx.hub)
        .await
        .unwrap();
    assert_eq!(c.encode(), c2.encode());
    assert_eq!(
        count(
            &raw,
            "SELECT count(*) FROM audit WHERE json_extract(record,'$.phase')='committed'"
        ),
        1
    );
    let p = k.private_policy(&fx.source).await.unwrap().unwrap();
    assert_eq!(
        (p.fenced, p.epoch, p.owner, p.kinds),
        (false, 2, cog(&fx.b), vec!["speech.start".to_owned()])
    );
}

#[tokio::test]
async fn ownership_kernel_relay_uses_overlay_without_rewriting_registration() {
    let fx = Fx::new();
    let k = fx.ready().await;
    k.open_window(Duration::from_secs(60)).await.unwrap();
    let context = |peer| RequestContext {
        invocation: std::sync::Arc::new(()),
        peer,
        local: fx.hub.public(),
        deadline: tokio::time::Instant::now() + Duration::from_secs(5),
    };
    for (peer, target) in [
        (fx.dev_a.public(), cog(&fx.a)),
        (fx.dev_b.public(), cog(&fx.b)),
    ] {
        let invite = k
            .invite(
                peer,
                Duration::from_secs(60),
                vec![Grant {
                    method: "hub.events".into(),
                    target: Some(target),
                    expires: 1000,
                    generation: 0,
                }],
            )
            .await
            .unwrap();
        let reply=k.handle(context(peer),json!({"method":"hub.enroll","target":null,"timeout_ms":1000,"correlation_id":id(800),"params":{"offer":{"versions":["2.0"]},"invite":invite}})).await;
        assert_eq!(reply["type"], "reply", "{reply}");
    }
    let request = |target: String, seq: u64, offset: u64| json!({"method":"hub.events","target":target,"timeout_ms":1000,"correlation_id":id(900+seq),"params":{"offset":offset,"events":[{"source":fx.source,"kind":"speech.start","seq":seq,"logical_time":7,"correlation_id":id(700+seq),"payload":{"text":SECRET}}]}});
    let original = request(cog(&fx.a), 1, 0);
    assert_eq!(
        k.handle(context(fx.dev_a.public()), original.clone()).await["result"]["next_offset"],
        1
    );
    assert_eq!(
        k.handle(context(fx.dev_b.public()), request(cog(&fx.b), 2, 0))
            .await["error"]["code"],
        "permission_denied"
    );
    let prep = k
        .prepare_private_transfer(
            "admin",
            fx.req(1, &fx.a, 1, &fx.b, &["speech.start"]),
            &fx.hub,
        )
        .await
        .unwrap();
    assert_eq!(
        k.handle(context(fx.dev_a.public()), request(cog(&fx.a), 2, 1))
            .await["error"]["code"],
        "permission_denied"
    );
    k.commit_private_transfer("admin", &id(1), &fx.acks(&prep), &fx.hub)
        .await
        .unwrap();
    // Immutable retry succeeds but cannot reinstall its old source policy.
    k.register(fx.reg_a()).await.unwrap();
    assert_eq!(
        k.private_policy(&fx.source).await.unwrap().unwrap().owner,
        cog(&fx.b)
    );
    assert_eq!(
        k.handle(context(fx.dev_a.public()), original).await["result"]["next_offset"],
        1
    );
    assert_eq!(
        k.handle(context(fx.dev_a.public()), request(cog(&fx.a), 2, 1))
            .await["error"]["code"],
        "permission_denied"
    );
    assert_eq!(
        k.handle(context(fx.dev_b.public()), request(cog(&fx.b), 2, 0))
            .await["result"]["next_offset"],
        1
    );
    assert_eq!(
        k.private_deliveries(&cog(&fx.b), &fx.source, 2)
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn ownership_ack_cannot_consume_uncaptured_same_epoch_delivery() {
    let fx = Fx::new();
    let k = fx.ready().await;
    let a = cog(&fx.a);
    let mut store = fx.store();
    store
        .admit_events("p", &a, 0, &[fx.event("speech.start", 1)])
        .unwrap();
    let captured = k.private_deliveries(&a, &fx.source, 1).await.unwrap();
    assert_eq!(captured.len(), 1);
    store
        .admit_events("p", &a, 1, &[fx.event("speech.start", 2)])
        .unwrap();
    // There is deliberately no numeric-watermark acknowledgment API now.
    // A genuine captured token cannot consume a later same-epoch delivery.
    k.ack_private_events(&a, &fx.source, 1, &captured[0].0)
        .await
        .unwrap();
    let later = k.private_deliveries(&a, &fx.source, 1).await.unwrap();
    assert_eq!(later.len(), 1);
    assert_eq!(later[0].1["seq"], 2);
    // Identical retry consumes no new data and stays scoped after reopen.
    drop(k);
    let k = fx.open();
    k.ack_private_events(&a, &fx.source, 1, &captured[0].0)
        .await
        .unwrap();
    assert_eq!(
        k.private_deliveries(&a, &fx.source, 1).await.unwrap(),
        later
    );
    k.ack_private_events(&a, &fx.source, 1, &later[0].0)
        .await
        .unwrap();
    assert!(
        k.private_deliveries(&a, &fx.source, 1)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn ownership_commit_purges_payloads_and_fences_admission_and_delivery() {
    let fx = Fx::new();
    let k = fx.ready().await;
    let (a, b) = (cog(&fx.a), cog(&fx.b));
    let raw = fx.raw();
    let mut s = fx.store();
    let batch = [fx.event("speech.start", 1)];
    assert_eq!(s.admit_events("p", &a, 0, &batch).unwrap(), 1);
    assert!(
        holds_secret(&raw),
        "fixture must hold plaintext before the purge"
    );
    // Legacy APIs neither show nor consume private payloads; scoped APIs are epoch bound.
    assert!(s.event_deliveries(&a).unwrap().is_empty() && s.pending_events(&a).unwrap().is_empty());
    s.ack_events(&a, 100).unwrap();
    let captured = k.private_deliveries(&a, &fx.source, 1).await.unwrap();
    assert_eq!(captured.len(), 1);
    assert!(matches!(
        k.private_deliveries(&a, &fx.source, 2).await,
        Err(Error::Denied)
    ));
    assert!(matches!(
        k.private_deliveries(&b, &fx.source, 1).await,
        Err(Error::Denied)
    ));
    let prep = k
        .prepare_private_transfer(
            "admin",
            fx.req(1, &fx.a, 1, &fx.b, &["speech.start"]),
            &fx.hub,
        )
        .await
        .unwrap();
    // Fenced: neither side can read nor ack.
    assert!(matches!(
        k.private_deliveries(&a, &fx.source, 1).await,
        Err(Error::Denied)
    ));
    assert!(matches!(
        k.ack_private_events(&a, &fx.source, 1, &captured[0].0)
            .await,
        Err(Error::Denied)
    ));
    k.commit_private_transfer("admin", &id(1), &fx.acks(&prep), &fx.hub)
        .await
        .unwrap();
    assert!(
        !holds_secret(&raw),
        "plaintext must be purged from events AND retry retention"
    );
    assert_eq!(count(&raw, "SELECT count(*) FROM events"), 0);
    // Permanent receipt/watermark survive: identical retry succeeds, changed payload conflicts.
    assert_eq!(s.admit_events("p", &a, 0, &batch).unwrap(), 1);
    let changed =
        [json!({"source":fx.source,"kind":"speech.start","seq":1,"payload":{"text":"other"}})];
    assert!(matches!(
        s.admit_events("p", &a, 0, &changed),
        Err(Error::Conflict(_))
    ));
    // Old owner is out; new owner cannot replay old seq (watermark follows source).
    assert!(matches!(
        s.admit_events("p", &a, 1, &[fx.event("speech.start", 2)]),
        Err(Error::Denied)
    ));
    assert!(matches!(
        s.admit_events("q", &b, 0, &[fx.event("speech.start", 1)]),
        Err(Error::Conflict(_))
    ));
    // Omitted kind is unavailable, not still owned.
    assert!(matches!(
        s.admit_events("q", &b, 0, &[fx.event("speech.end", 2)]),
        Err(Error::Denied)
    ));
    assert_eq!(
        s.admit_events("q", &b, 0, &[fx.event("speech.start", 2)])
            .unwrap(),
        1
    );
    // Stale epoch tokens cannot touch the new owner's delivery.
    assert!(matches!(
        k.private_deliveries(&b, &fx.source, 1).await,
        Err(Error::Denied)
    ));
    assert!(matches!(
        k.ack_private_events(&b, &fx.source, 1, &captured[0].0)
            .await,
        Err(Error::Denied)
    ));
    let live = k.private_deliveries(&b, &fx.source, 2).await.unwrap();
    assert_eq!(live.len(), 1);
    k.ack_private_events(&b, &fx.source, 2, &live[0].0)
        .await
        .unwrap();
    assert!(
        k.private_deliveries(&b, &fx.source, 2)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        k.private_deliveries(&a, &fx.source, 1).await,
        Err(Error::Denied)
    ));
}

#[tokio::test]
async fn ownership_audit_failure_rolls_back_prepare_and_commit() {
    let fx = Fx::new();
    let k = fx.ready().await;
    let raw = fx.raw();
    let mut s = fx.store();
    let a = cog(&fx.a);
    s.admit_events("p", &a, 0, &[fx.event("speech.start", 1)])
        .unwrap();
    let trap = "CREATE TRIGGER fail_transfer_audit BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='operator.private_transfer' BEGIN SELECT RAISE(ABORT,'audit down'); END;";
    raw.execute_batch(trap).unwrap();
    let r = fx.req(1, &fx.a, 1, &fx.b, &["speech.start"]);
    assert!(
        k.prepare_private_transfer("admin", r.clone(), &fx.hub)
            .await
            .is_err()
    );
    assert!(!k.private_policy(&fx.source).await.unwrap().unwrap().fenced);
    assert_eq!(count(&raw, "SELECT count(*) FROM private_transfer"), 0);
    raw.execute_batch("DROP TRIGGER fail_transfer_audit")
        .unwrap();
    let prep = k
        .prepare_private_transfer("admin", r, &fx.hub)
        .await
        .unwrap();
    raw.execute_batch(trap).unwrap();
    let acks = fx.acks(&prep);
    assert!(
        k.commit_private_transfer("admin", &id(1), &acks, &fx.hub)
            .await
            .is_err()
    );
    // Nothing partially activated or purged; still fenced for BOTH owners.
    let p = k.private_policy(&fx.source).await.unwrap().unwrap();
    assert_eq!((p.fenced, p.epoch, p.owner), (true, 1, a.clone()));
    assert_eq!(count(&raw, "SELECT count(*) FROM events"), 1);
    assert!(holds_secret(&raw));
    assert_eq!(
        count(
            &raw,
            "SELECT count(*) FROM private_transfer WHERE state='committed'"
        ),
        0
    );
    assert_eq!(
        count(
            &raw,
            "SELECT count(*) FROM watermarks WHERE target=(SELECT new_coglet FROM private_transfer)"
        ),
        0,
        "no partial watermark carry"
    );
    assert!(matches!(
        s.admit_events("p", &cog(&fx.b), 0, &[fx.event("speech.start", 5)]),
        Err(Error::Denied)
    ));
    raw.execute_batch("DROP TRIGGER fail_transfer_audit")
        .unwrap();
    k.commit_private_transfer("admin", &id(1), &acks, &fx.hub)
        .await
        .unwrap();
    assert_eq!(
        k.private_policy(&fx.source).await.unwrap().unwrap().owner,
        cog(&fx.b)
    );
}

#[tokio::test]
async fn ownership_reopen_keeps_fence_and_reverse_uses_higher_epoch() {
    let fx = Fx::new();
    let ra = fx.reg_a();
    let k = fx.ready().await;
    let prep = k
        .prepare_private_transfer(
            "admin",
            fx.req(1, &fx.a, 1, &fx.b, &["speech.start"]),
            &fx.hub,
        )
        .await
        .unwrap();
    drop(k);
    // Independent reopen: fence is durable, neither owner is active.
    let k = fx.open();
    assert!(k.private_policy(&fx.source).await.unwrap().unwrap().fenced);
    assert!(matches!(
        fx.store()
            .admit_events("p", &cog(&fx.a), 0, &[fx.event("speech.start", 1)]),
        Err(Error::Denied)
    ));
    k.commit_private_transfer("admin", &id(1), &fx.acks(&prep), &fx.hub)
        .await
        .unwrap();
    drop(k);
    let k = fx.open();
    let p = k.private_policy(&fx.source).await.unwrap().unwrap();
    assert_eq!((p.owner.as_str(), p.epoch), (cog(&fx.b).as_str(), 2));
    // The old identical registration cannot reacquire the transferred source.
    k.register(ra.clone()).await.unwrap();
    let after_retry = k.private_policy(&fx.source).await.unwrap().unwrap();
    assert_eq!((after_retry.owner, after_retry.epoch), (cog(&fx.b), 2));
    // Stale CAS and id reuse refuse; reverse transfer allocates epoch 3.
    assert!(matches!(
        k.prepare_private_transfer(
            "admin",
            fx.req(2, &fx.a, 1, &fx.b, &["speech.start"]),
            &fx.hub
        )
        .await,
        Err(Error::Conflict(_))
    ));
    assert!(
        k.prepare_private_transfer(
            "admin",
            fx.req(1, &fx.b, 2, &fx.a, &["speech.start"]),
            &fx.hub
        )
        .await
        .is_err()
    );
    let back = k
        .prepare_private_transfer(
            "admin",
            fx.req(2, &fx.b, 2, &fx.a, &["speech.start"]),
            &fx.hub,
        )
        .await
        .unwrap();
    assert_eq!((back.terms().old_epoch, back.terms().new_epoch), (2, 3));
    k.commit_private_transfer("admin", &id(2), &fx.acks(&back), &fx.hub)
        .await
        .unwrap();
    let p = k.private_policy(&fx.source).await.unwrap().unwrap();
    assert_eq!((p.owner.as_str(), p.epoch), (cog(&fx.a).as_str(), 3));
    // Old epochs can never be reused: expected epoch 1 or 2 is stale forever.
    for stale in [1, 2] {
        assert!(matches!(
            k.prepare_private_transfer(
                "admin",
                fx.req(3, &fx.a, stale, &fx.b, &["speech.start"]),
                &fx.hub
            )
            .await,
            Err(Error::Conflict(_))
        ));
    }
    k.register(ra).await.unwrap();
    let epochs: Vec<String> = fx
        .raw()
        .prepare("SELECT terms FROM private_transfer ORDER BY rowid")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|t| t.unwrap())
        .collect();
    assert_eq!(epochs.len(), 2);
}

#[tokio::test]
async fn ownership_pending_transfer_blocks_participant_and_source_registration() {
    let fx = Fx::new();
    let k = fx.ready().await;
    k.prepare_private_transfer(
        "admin",
        fx.req(1, &fx.a, 1, &fx.b, &["speech.start"]),
        &fx.hub,
    )
    .await
    .unwrap();
    let audits = count(&fx.raw(), "SELECT count(*) FROM audit");
    // Identical retries are read-only and preserve the fence. Writers that
    // attempt a different registration remain forbidden.
    k.register(fx.reg_a()).await.unwrap();
    k.register(fx.reg_b()).await.unwrap();
    assert_eq!(count(&fx.raw(), "SELECT count(*) FROM audit"), audits);
    assert!(k.private_policy(&fx.source).await.unwrap().unwrap().fenced);
    for mut changed in [fx.reg_a(), fx.reg_b()] {
        changed.grant_generation += 1;
        assert!(matches!(k.register(changed).await, Err(Error::Conflict(_))));
    }
    let claimant = reg(&fx.hub, &key(6), &key(7), fx.speech(&["speech.start"]));
    assert!(k.register(claimant).await.is_err());
    // Unrelated registrations are unaffected.
    k.register(reg(&fx.hub, &key(31), &key(32), vec![]))
        .await
        .unwrap();
    // Registry JSON of participants was never rewritten.
    let text: String = fx
        .raw()
        .query_row(
            "SELECT config FROM registry WHERE target=?1",
            [cog(&fx.a)],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Registration>(&text).unwrap(),
        fx.reg_a()
    );
}
