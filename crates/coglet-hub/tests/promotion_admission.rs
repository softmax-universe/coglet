//! Fixture authorities prove local storage admission, never native qualification.
#[path = "promotion/baseline.rs"]
mod baseline;
#[path = "promotion/dispatch_check.rs"]
mod dispatch_check;
#[path = "promotion/fixture.rs"]
mod fixture;
use fixture::*;
#[path = "promotion/signing_reservations.rs"]
mod signing_reservations;
use coglet_hub::kernel::promotion::BoundaryIntent;
use coglet_hub::kernel::promotion::{
    BuiltCandidate, GateAuthority, GateBinding, GateReport, PromotionAuthority, PromotionCaller,
    TicketLink,
};
use coglet_hub::{Kernel, Registration};
use coglet_proto::manage_patch::{Patch, code_tree_hash};
use coglet_proto::{
    authority::Grant,
    signing,
    transport::{OperationHandler, RequestContext},
    wire,
};
use iroh::{EndpointId, SecretKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::{sync::Arc, time::Duration};

async fn setup_dispatch(root: &std::path::Path) -> (Kernel, EndpointId, String, SecretKey) {
    let device = SecretKey::generate();
    let (kernel, hub, target) = setup_with_device(
        root,
        &SecretKey::generate(),
        &["manage.patch"],
        device.public(),
    )
    .await;
    (kernel, hub, target, device)
}

async fn connect_dispatch(
    k: &Kernel,
    device_key: SecretKey,
) -> (
    iroh::Endpoint,
    coglet_mock::lifecycle::LifecyclePeer,
    coglet_proto::transport::Session,
) {
    use coglet_mock::lifecycle::LifecyclePeer;
    let router = LifecyclePeer::bind(SecretKey::from_bytes(&[42; 32]))
        .await
        .unwrap();
    let device = LifecyclePeer::bind(device_key).await.unwrap();
    // These tests need the real sender, router custody, and a negotiated
    // Session. The receiver intentionally refuses all promotion effects.
    let (peer, device, hub) = LifecyclePeer::connect(device, &router, Arc::new(k.clone()))
        .await
        .unwrap();
    tokio::spawn(hub.clone().serve(Arc::new(k.clone())));
    let reply = device
        .request(
            json!({"method":"hub.enroll","target":null,"timeout_ms":5000,
        "correlation_id":"44".repeat(16),"params":{"offer":{"versions":["2.0"]},"invite":null}}),
        )
        .await
        .unwrap();
    assert_eq!(reply["type"], "reply", "{reply}");
    (router, peer, hub)
}

fn unsigned_operation(db: &rusqlite::Connection) -> String {
    db.query_row(
        "SELECT operation_id FROM promotion_unsigned_intents_v1",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

fn fixture_intent(b: &GateBinding, g: u64) -> BoundaryIntent {
    let key = SecretKey::from_bytes(&[42; 32]);
    let mut value = json!({"revision":b.candidate,"generation":g,
        "files":fixture_files().into_iter().map(|(path,bytes)|json!({"path":path,"bytes":bytes})).collect::<Vec<_>>(),
        "signature":"0".repeat(128)});
    if let Some(base) = &b.base {
        value["base"] = json!(base);
    }
    sign_fixture(&mut value, &key, &b.coglet);
    let patch = wire::encode(&value).unwrap();
    BoundaryIntent {
        sha256: hex::encode(Sha256::digest(&patch)),
        patch,
        base_files: BTreeMap::new(),
    }
}
fn sign_fixture(value: &mut Value, key: &SecretKey, target: &str) {
    let patch = Patch::from_value(value.clone()).unwrap();
    let signature = key.sign(&patch.preimage(&key.public().to_string(), target).unwrap());
    value["signature"] = json!(hex::encode(signature.to_bytes()));
}

#[tokio::test]
async fn optional_unverified_approval_is_rejected_without_secret_in_audit() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    let mut v = propose(&target, "1");
    v["approval_ref"] = json!("secret:must-not-reach-audit");
    assert_eq!(
        request(&k, caller(), &v).await["error"]["code"],
        "permission_denied"
    );
    assert!(
        !serde_json::to_string(&k.audit().await.unwrap())
            .unwrap()
            .contains("secret:must-not-reach-audit")
    );
}

#[tokio::test]
async fn rejection_receipt_is_exact_after_fault_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target) = setup(dir.path()).await;
    let mut v = propose(&target, "1");
    v["expected_generation"] = json!(1);
    let bytes = wire::encode(&v).unwrap();
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    let before = k.audit().await.unwrap();
    db.execute_batch("CREATE TRIGGER fail_rejection BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'fault'); END;").unwrap();
    assert!(
        k.promotion_request(caller(), bytes.clone(), Arc::new(FixtureAuthority),)
            .await
            .is_err()
    );
    assert_eq!(k.audit().await.unwrap(), before);
    db.execute_batch("DROP TRIGGER fail_rejection").unwrap();
    let receipt = k
        .promotion_request(caller(), bytes.clone(), Arc::new(FixtureAuthority))
        .await
        .unwrap();
    assert_eq!(wire::decode(&receipt).unwrap()["error"]["code"], "conflict");
    drop(k);
    let k = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    let before = k.audit().await.unwrap();
    assert_eq!(
        k.promotion_request(caller(), bytes, Arc::new(FixtureAuthority),)
            .await
            .unwrap(),
        receipt
    );
    assert_eq!(k.audit().await.unwrap(), before);
}

#[tokio::test]
async fn proposal_rejects_wrong_base_generation_policy_and_ended_ticket() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    for (id, field, value) in [
        ("1", "base", json!("c".repeat(64))),
        ("2", "expected_generation", json!(1)),
        ("3", "policy_revision", json!("c".repeat(32))),
    ] {
        let mut v = propose(&target, id);
        v[field] = value;
        assert_eq!(
            request(&k, caller(), &v).await["error"]["code"],
            "conflict",
            "{field}"
        );
    }
    let mut c = caller();
    c.ticket = Some(TicketLink {
        ticket_id: "e".repeat(32),
        revision: 1,
        evidence_ref: "artifact:done".into(),
    });
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    db.execute(
        "INSERT INTO ended_tickets(actor,ticket) VALUES(?1,?2)",
        rusqlite::params![c.actor, "e".repeat(32)],
    )
    .unwrap();
    assert_eq!(
        request(&k, c, &propose(&target, "4")).await["error"]["code"],
        "permission_denied"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_proposals", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn simultaneous_distinct_requests_have_one_pending_proposal() {
    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target) = setup(dir.path()).await;
    let other = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    let first = propose(&target, "1");
    let second = propose(&target, "2");
    let (a, b) = tokio::join!(
        request(&k, caller(), &first),
        request(&other, caller(), &second)
    );
    assert_eq!(
        [a["ok"].as_bool().unwrap(), b["ok"].as_bool().unwrap()]
            .iter()
            .filter(|&&v| v)
            .count(),
        1
    );
    let denied = if a["ok"] == true { b } else { a };
    assert_eq!(denied["error"]["code"], "conflict");
}

#[tokio::test]
async fn same_actor_and_id_on_other_target_does_not_alias_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    assert_eq!(
        request(&k, caller(), &propose(&target, "1")).await["ok"],
        true
    );
    let other_target = format!("coglet:{}", "9".repeat(64));
    assert_eq!(
        request(&k, caller(), &propose(&other_target, "1")).await["error"]["code"],
        "permission_denied"
    );
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_receipts", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
}

#[tokio::test]
async fn generation_overflow_leaves_proposal_unactivated() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    let p = request(&k, caller(), &propose(&target, "1")).await;
    let mut v = json!({"version":"0.1","op":"promote","correlation_id":"2".repeat(32),"coglet":target,
        "proposal_id":p["result"]["proposal_id"],"expected_generation":0});
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    db.execute(
        "UPDATE promotion_state SET generation=?1",
        [u64::MAX.to_string()],
    )
    .unwrap();
    v["expected_generation"] = json!(u64::MAX);
    v["correlation_id"] = json!("3".repeat(32));
    assert_eq!(
        request(&k, caller(), &v).await["error"]["code"],
        "unavailable"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_outbox", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT state FROM promotion_state", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "proposed"
    );
}

#[tokio::test]
async fn invalid_boundary_bindings_or_bundle_hash_never_enter_outbox() {
    use coglet_hub::kernel::promotion::{BoundaryIntent, PromotionBoundary};
    struct InvalidBoundary(EndpointId, &'static str);
    impl PromotionBoundary for InvalidBoundary {
        fn prepare(&self, b: &GateBinding, g: u64) -> coglet_hub::Result<BoundaryIntent> {
            assert_eq!(self.0, SecretKey::from_bytes(&[42; 32]).public());
            let mut intent = fixture_intent(b, g);
            let mut value = wire::decode(&intent.patch).unwrap();
            match self.1 {
                "generation" => value["generation"] = json!(g + 1),
                "sha256" => intent.sha256 = "0".repeat(64),
                "revision" => value["revision"] = json!("c".repeat(64)),
                "base" => value["base"] = json!("c".repeat(64)),
                "path" => value["files"][0]["path"] = json!("../data/private"),
                "tree" => value["files"][0]["bytes"] = json!("00"),
                "missing_executable" => value["files"][0]["path"] = json!("other"),
                "initial_snapshot" => intent.base_files = fixture_files(),
                "signature" => value["signature"] = json!("0".repeat(128)),
                "router" | "coglet" | "encoding" => {}
                _ => unreachable!(),
            }
            if !matches!(self.1, "signature" | "sha256") {
                let key = if self.1 == "router" {
                    SecretKey::generate()
                } else {
                    SecretKey::from_bytes(&[42; 32])
                };
                let target = if self.1 == "coglet" {
                    format!("coglet:{}", "9".repeat(64))
                } else {
                    b.coglet.clone()
                };
                sign_fixture(&mut value, &key, &target);
            }
            intent.patch = wire::encode(&value).unwrap();
            if self.1 == "encoding" {
                intent.patch.push(0);
            }
            if self.1 != "sha256" {
                intent.sha256 = hex::encode(Sha256::digest(&intent.patch));
            }
            Ok(intent)
        }
    }
    for (id, field) in [
        ("2", "generation"),
        ("3", "sha256"),
        ("4", "revision"),
        ("5", "base"),
        ("6", "path"),
        ("7", "signature"),
        ("8", "router"),
        ("9", "coglet"),
        ("a", "encoding"),
        ("b", "tree"),
        ("c", "missing_executable"),
        ("d", "initial_snapshot"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (k, hub, target, device_key) = setup_dispatch(dir.path()).await;
        let p = request(&k, caller(), &propose(&target, "1")).await;
        let v = json!({"version":"0.1","op":"promote","correlation_id":id.repeat(32),"coglet":target,
            "proposal_id":p["result"]["proposal_id"],"expected_generation":0});
        assert_eq!(
            request(&k, caller(), &v).await["result"]["state"],
            "activating"
        );
        let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
        let (router, peer, session) = connect_dispatch(&k, device_key).await;
        assert!(
            k.dispatch_promotion(
                &target,
                &unsigned_operation(&db),
                session,
                Arc::new(FixtureAuthority),
                Arc::new(InvalidBoundary(hub, field)),
            )
            .await
            .is_err(),
            "{field}"
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM promotion_outbox", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0,
            "{field}"
        );
        assert_eq!(
            db.query_row("SELECT generation FROM promotion_state", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "1"
        );
        peer.close().await;
        router.close().await;
    }
}

#[test]
fn incompatible_unreleased_outbox_schema_fails_closed_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    db.execute_batch(
        "CREATE TABLE promotion_outbox(operation_id TEXT PRIMARY KEY,intent BLOB NOT NULL);",
    )
    .unwrap();
    assert!(
        Kernel::open(
            dir.path(),
            SecretKey::generate().public(),
            Arc::new(|| Some(1))
        )
        .is_err()
    );
}

#[tokio::test]
async fn admission_rejects_a_different_valid_delegation_at_the_same_generation() {
    let dir = tempfile::tempdir().unwrap();
    let key = SecretKey::generate();
    let (k, hub, target) = setup_with_coglet_key(dir.path(), &key).await;
    let path = dir.path().join("kernel.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    let original: String = db
        .query_row("SELECT signed FROM proto_delegations", [], |r| r.get(0))
        .unwrap();
    let mut signed: Value = serde_json::from_str(&original).unwrap();
    let device = signed["statement"]["device"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    signed["statement"]["expires"] = json!(999);
    let signature = key.sign(&signing::preimage("delegation", &signed["statement"]).unwrap());
    signed["signature"] = json!(hex::encode(signature.to_bytes()));
    // Deliberately bypass the operator replacement rules to simulate row drift.
    assert_eq!(
        db.execute(
            "UPDATE proto_delegations SET signed=?1",
            [signed.to_string()]
        )
        .unwrap(),
        1
    );
    coglet_proto::authority::Authority::open(path)
        .unwrap()
        .authorize_delegation(hub, device, &target, "manage.patch", || Some(1), 9)
        .unwrap();
    let input = propose(&target, "1");
    let reply = request(&k, caller(), &input).await;
    assert_eq!(reply["error"]["code"], "permission_denied", "{reply}");
    db.execute("UPDATE proto_delegations SET signed=?1", [original])
        .unwrap();
    assert_eq!(request(&k, caller(), &input).await, reply);
    assert_eq!(
        request(&k, caller(), &propose(&target, "2")).await["result"]["state"],
        "proposed"
    );
}

#[tokio::test]
async fn admission_checks_canonical_authority_counters_without_narrowing_u64() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    for (request_id, fault, repair) in [
        (
            "1",
            "UPDATE proto_grants SET expires='+1000'",
            "UPDATE proto_grants SET expires='1000'",
        ),
        (
            "2",
            "UPDATE proto_grants SET generation='03'",
            "UPDATE proto_grants SET generation='3'",
        ),
        (
            "3",
            "UPDATE proto_delegations SET generation='09'",
            "UPDATE proto_delegations SET generation='9'",
        ),
    ] {
        db.execute_batch(fault).unwrap();
        let reply = request(&k, caller(), &propose(&target, request_id)).await;
        assert_eq!(
            reply["error"]["code"], "permission_denied",
            "{fault}: {reply}"
        );
        db.execute_batch(repair).unwrap();
    }

    let config: String = db
        .query_row("SELECT config FROM registry", [], |row| row.get(0))
        .unwrap();
    let mut registration: Registration = serde_json::from_str(&config).unwrap();
    registration.grant_generation = u64::MAX;
    db.execute(
        "UPDATE registry SET config=?1",
        [serde_json::to_string(&registration).unwrap()],
    )
    .unwrap();
    db.execute(
        "UPDATE proto_grants SET generation=?1,expires=?1",
        [u64::MAX.to_string()],
    )
    .unwrap();
    assert_eq!(
        request(&k, caller(), &propose(&target, "4")).await["result"]["state"],
        "proposed"
    );
}

#[tokio::test]
async fn admission_requires_fresh_nondecreasing_unix_time() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    for (initial, final_sample, allowed) in [
        (Some(2), Some(999), true),
        (Some(2), Some(1), false),
        (Some(2), Some(1000), false),
        (Some(2), None, false),
        (None, None, false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (k, hub, target) = setup(dir.path()).await;
        drop(k);
        let reads = Arc::new(AtomicUsize::new(0));
        let samples = reads.clone();
        let k = Kernel::open(
            dir.path(),
            hub,
            Arc::new(move || match samples.fetch_add(1, Ordering::Relaxed) {
                0 => initial,
                1 => final_sample,
                _ => panic!("unexpected Unix clock read"),
            }),
        )
        .unwrap();
        let input = propose(&target, "1");
        let reply = request(&k, caller(), &input).await;
        assert_eq!(
            reply["ok"], allowed,
            "{initial:?}, {final_sample:?}: {reply}"
        );
        if !allowed {
            assert_eq!(reply["error"]["code"], "permission_denied");
        }
        let expected_reads = if initial.is_some() { 2 } else { 1 };
        assert_eq!(reads.load(Ordering::Relaxed), expected_reads);
        assert_eq!(request(&k, caller(), &input).await, reply);
        assert_eq!(reads.load(Ordering::Relaxed), expected_reads);
    }
}

#[tokio::test]
async fn dispatch_rechecks_expiry_after_preparation_and_keeps_burned_generation() {
    use coglet_hub::kernel::promotion::PromotionBoundary;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct AdvanceClock(Arc<AtomicU64>);
    impl PromotionBoundary for AdvanceClock {
        fn prepare(&self, b: &GateBinding, g: u64) -> coglet_hub::Result<BoundaryIntent> {
            self.0.store(1000, Ordering::Relaxed);
            Ok(fixture_intent(b, g))
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target, device_key) = setup_dispatch(dir.path()).await;
    drop(k);
    let now = Arc::new(AtomicU64::new(1));
    let sample = now.clone();
    let k = Kernel::open(
        dir.path(),
        hub,
        Arc::new(move || Some(sample.load(Ordering::Relaxed))),
    )
    .unwrap();
    let proposed = request(&k, caller(), &propose(&target, "1")).await;
    let input = json!({"version":"0.1","op":"promote","correlation_id":"2".repeat(32),"coglet":target,
        "proposal_id":proposed["result"]["proposal_id"],"expected_generation":0});
    let reply = request(&k, caller(), &input).await;
    assert_eq!(reply["result"]["state"], "activating");
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    let operation = unsigned_operation(&db);
    let (router, peer, session) = connect_dispatch(&k, device_key).await;
    let signer = Arc::new(AdvanceClock(now.clone()));
    assert!(
        k.dispatch_promotion(
            &target,
            &operation,
            session.clone(),
            Arc::new(FixtureAuthority),
            signer.clone()
        )
        .await
        .is_err()
    );
    now.store(1, Ordering::Relaxed);
    assert!(matches!(
        k.dispatch_promotion(
            &target,
            &operation,
            session,
            Arc::new(FixtureAuthority),
            signer
        )
        .await,
        Err(coglet_hub::Error::Unavailable)
    ));
    assert_eq!(request(&k, caller(), &input).await, reply);
    peer.close().await;
    router.close().await;
    let (state, generation, watermark, outbox): (String, String, String, i64) = db
        .query_row(
            "SELECT s.state,s.generation,w.generation,(SELECT count(*) FROM promotion_outbox)
             FROM promotion_state s JOIN promotion_signing_watermarks w USING(target)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        (
            state.as_str(),
            generation.as_str(),
            watermark.as_str(),
            outbox
        ),
        ("activating", "1", "1", 0)
    );
}

#[tokio::test]
async fn shared_authority_storage_fault_does_not_consume_request_id() {
    for (fault, repair) in [
        (
            "ALTER TABLE proto_grants RENAME TO saved_grants",
            "ALTER TABLE saved_grants RENAME TO proto_grants",
        ),
        (
            "CREATE TABLE saved_delegations AS SELECT signed FROM proto_delegations;
             UPDATE proto_delegations SET signed='{'",
            "UPDATE proto_delegations SET signed=(SELECT signed FROM saved_delegations);
             DROP TABLE saved_delegations",
        ),
        (
            "CREATE TRIGGER fault_signed AFTER INSERT ON promotion_proposals BEGIN
                 UPDATE proto_delegations SET signed='{';
             END",
            "DROP TRIGGER fault_signed",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (k, _, target) = setup(dir.path()).await;
        let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
        db.execute_batch(fault).unwrap();
        let input = wire::encode(&propose(&target, "1")).unwrap();
        let before = k.audit().await.unwrap();
        assert!(
            k.promotion_request(caller(), input.clone(), Arc::new(FixtureAuthority),)
                .await
                .is_err(),
            "{fault}"
        );
        assert_eq!(k.audit().await.unwrap(), before);
        db.execute_batch(repair).unwrap();
        let reply = k
            .promotion_request(caller(), input, Arc::new(FixtureAuthority))
            .await
            .unwrap();
        assert_eq!(wire::decode(&reply).unwrap()["result"]["state"], "proposed");
    }
}

struct ChangingAuthority(std::sync::atomic::AtomicUsize);
impl GateAuthority for ChangingAuthority {
    fn verify(&self, _: &GateReport, _: &GateBinding) -> coglet_hub::Result<()> {
        Ok(())
    }
}
impl PromotionAuthority for ChangingAuthority {
    fn executable_policy(
        &self,
        _: &GateBinding,
        _: &BuiltCandidate,
        files: &BTreeMap<String, String>,
    ) -> coglet_hub::Result<()> {
        // Exact fixture allowlist only: this is not a production ABI policy.
        if files == &fixture_files() {
            Ok(())
        } else {
            Err(coglet_hub::Error::Invalid)
        }
    }
    fn now_ms(&self) -> coglet_hub::Result<u64> {
        Ok(10)
    }
    fn authorize(&self, _: &PromotionCaller, _: &str, _: &str) -> coglet_hub::Result<String> {
        Ok(format!(
            "grant-{}",
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ))
    }
    fn built_candidate(&self, b: &GateBinding) -> coglet_hub::Result<BuiltCandidate> {
        FixtureAuthority.built_candidate(b)
    }
    fn approval(
        &self,
        c: &PromotionCaller,
        b: &GateBinding,
        id: &str,
        r: &str,
    ) -> coglet_hub::Result<()> {
        FixtureAuthority.approval(c, b, id, r)
    }
    fn compatibility(&self, b: &GateBinding, built: &BuiltCandidate) -> coglet_hub::Result<()> {
        FixtureAuthority.compatibility(b, built)
    }
    fn ticket(
        &self,
        c: &PromotionCaller,
        b: &GateBinding,
        t: &TicketLink,
        v: &Value,
        built: &BuiltCandidate,
    ) -> coglet_hub::Result<coglet_hub::kernel::promotion::TicketRules> {
        FixtureAuthority.ticket(c, b, t, v, built)
    }
}
#[tokio::test]
async fn authority_cas_rejection_rolls_back_proposal_but_retains_receipt_and_audit() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    let authority = Arc::new(ChangingAuthority(std::sync::atomic::AtomicUsize::new(0)));
    let bytes = wire::encode(&propose(&target, "2")).unwrap();
    let reply = k
        .promotion_request(caller(), bytes, authority)
        .await
        .unwrap();
    assert_eq!(wire::decode(&reply).unwrap()["error"]["code"], "conflict");
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_proposals", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_receipts", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        k.audit().await.unwrap().last().unwrap()["phase"],
        "rejected"
    );
    assert_eq!(
        request(&k, caller(), &propose(&target, "3")).await["result"]["state"],
        "proposed"
    );
}
#[tokio::test]
async fn promote_admits_one_exact_unsigned_intent_without_claiming_activation() {
    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target) = setup(dir.path()).await;
    let p = request(&k, caller(), &propose(&target, "1")).await;
    let v = json!({"version":"0.1","op":"promote","correlation_id":"2".repeat(32),"coglet":target,
        "proposal_id":p["result"]["proposal_id"],"expected_generation":0});
    let input = wire::encode(&v).unwrap();
    let receipt = k
        .promotion_request(caller(), input.clone(), Arc::new(FixtureAuthority))
        .await
        .unwrap();
    assert_eq!(
        wire::decode(&receipt).unwrap()["result"]["state"],
        "activating"
    );
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM promotion_unsigned_intents_v1",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    let (bytes, operation_id): (Vec<u8>, String) = db
        .query_row(
            "SELECT intent,operation_id FROM promotion_unsigned_intents_v1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let metadata = wire::decode(&bytes).unwrap();
    assert_eq!(metadata["domain"], "coglet.promotion.unsigned/v1");
    assert!(metadata.get("intent").is_none());
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_outbox", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        metadata["proposal_request"]["correlation_id"],
        "1".repeat(32)
    );
    assert_eq!(metadata["operation_id"], operation_id);
    assert_eq!(metadata["proposal_context"]["actor"], caller().actor);
    assert_eq!(
        metadata["promote_request"]["correlation_id"],
        v["correlation_id"]
    );
    let (live, g): (Option<String>, String) = db
        .query_row(
            "SELECT live_commit,generation FROM promotion_state",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(live, None);
    assert_eq!(g, "1");
    let before_replacement = k.audit().await.unwrap();
    assert!(matches!(
        k.install_policy(
            wire::encode(&policy(&target, "b")).unwrap(),
            Some("a".repeat(32))
        )
        .await,
        Err(coglet_hub::Error::Conflict(_))
    ));
    assert_eq!(k.audit().await.unwrap(), before_replacement);
    assert_eq!(
        db.query_row("SELECT revision FROM policy_current", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "a".repeat(32)
    );
    assert_eq!(
        db.query_row("SELECT generation FROM promotion_state", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "1"
    );
    assert_eq!(
        db.query_row(
            "SELECT intent FROM promotion_unsigned_intents_v1",
            [],
            |r| r.get::<_, Vec<u8>>(0)
        )
        .unwrap(),
        bytes
    );
    drop(k);
    let k = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    assert_eq!(
        k.promotion_request(caller(), input, Arc::new(FixtureAuthority))
            .await
            .unwrap(),
        receipt
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM promotion_unsigned_intents_v1",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}

#[tokio::test]
async fn policy_replacement_invalidates_unactivated_proposal_and_audit_failure_is_atomic() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    request(&k, caller(), &propose(&target, "1")).await;
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'fault'); END;",
    )
    .unwrap();
    let next = wire::encode(&policy(&target, "b")).unwrap();
    assert!(
        k.install_policy(next.clone(), Some("a".repeat(32)))
            .await
            .is_err()
    );
    assert_eq!(
        db.query_row("SELECT state FROM promotion_proposals", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "proposed"
    );
    db.execute_batch("DROP TRIGGER fail_audit").unwrap();
    k.install_policy(next, Some("a".repeat(32))).await.unwrap();
    assert_eq!(
        db.query_row("SELECT state FROM promotion_proposals", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "invalidated"
    );
    let mut v = propose(&target, "2");
    v["policy_revision"] = json!("b".repeat(32));
    v["gates"][0]["policy_revision"] = json!("b".repeat(32));
    assert_eq!(
        request(&k, caller(), &v).await["result"]["state"],
        "proposed"
    );
}
struct ArtifactAuthority {
    compatible: bool,
    approved_id: String,
}
impl GateAuthority for ArtifactAuthority {
    fn verify(&self, r: &GateReport, b: &GateBinding) -> coglet_hub::Result<()> {
        FixtureAuthority.verify(r, b)
    }
}
impl PromotionAuthority for ArtifactAuthority {
    fn executable_policy(
        &self,
        _: &GateBinding,
        _: &BuiltCandidate,
        files: &BTreeMap<String, String>,
    ) -> coglet_hub::Result<()> {
        // Exact fixture allowlist only: this is not a production ABI policy.
        if files == &fixture_files() {
            Ok(())
        } else {
            Err(coglet_hub::Error::Invalid)
        }
    }
    fn now_ms(&self) -> coglet_hub::Result<u64> {
        Ok(10)
    }
    fn authorize(&self, c: &PromotionCaller, t: &str, o: &str) -> coglet_hub::Result<String> {
        FixtureAuthority.authorize(c, t, o)
    }
    fn built_candidate(&self, b: &GateBinding) -> coglet_hub::Result<BuiltCandidate> {
        FixtureAuthority.built_candidate(b)
    }
    fn compatibility(&self, _: &GateBinding, _: &BuiltCandidate) -> coglet_hub::Result<()> {
        if self.compatible {
            Ok(())
        } else {
            Err(coglet_hub::Error::Denied)
        }
    }
    fn approval(
        &self,
        _: &PromotionCaller,
        _: &GateBinding,
        id: &str,
        _: &str,
    ) -> coglet_hub::Result<()> {
        if id == self.approved_id {
            Ok(())
        } else {
            Err(coglet_hub::Error::Denied)
        }
    }
    fn ticket(
        &self,
        _: &PromotionCaller,
        _: &GateBinding,
        t: &TicketLink,
        v: &Value,
        b: &BuiltCandidate,
    ) -> coglet_hub::Result<coglet_hub::kernel::promotion::TicketRules> {
        if t.evidence_ref != "artifact:done"
            || b.signature_ref != "artifact:build"
            || v["candidate"] != fixture_revision()
        {
            return Err(coglet_hub::Error::Denied);
        }
        Ok(coglet_hub::kernel::promotion::TicketRules {
            required: vec![coglet_hub::kernel::promotion::GateRequirement {
                kind: coglet_hub::kernel::promotion::GateKind::HeadlessGame,
                suite: "game-v1".into(),
                max_age_ms: 50,
            }],
            human_approval: true,
        })
    }
}
#[tokio::test]
async fn ticket_only_human_approval_rejects_missing_reference_without_proposal_or_outbox() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    assert_eq!(policy(&target, "a")["human_approval"], false);
    let mut c = caller();
    c.ticket = Some(TicketLink {
        ticket_id: "e".repeat(32),
        revision: 1,
        evidence_ref: "artifact:done".into(),
    });
    let mut v = propose(&target, "1");
    let mut game = v["gates"][0].clone();
    game["kind"] = json!("headless_game");
    game["suite"] = json!("game-v1");
    v["gates"].as_array_mut().unwrap().push(game);
    assert!(v.get("approval_ref").is_none());
    let authority = Arc::new(ArtifactAuthority {
        compatible: true,
        approved_id: "2".repeat(32),
    });
    let before = k.audit().await.unwrap();
    let rejected = k
        .promotion_request(c.clone(), wire::encode(&v).unwrap(), authority.clone())
        .await
        .unwrap();
    assert_eq!(
        wire::decode(&rejected).unwrap()["error"]["code"],
        "permission_denied"
    );
    let audit = k.audit().await.unwrap();
    assert_eq!(audit.len(), before.len() + 1);
    assert_eq!(audit.last().unwrap()["phase"], "rejected");
    assert_eq!(audit.last().unwrap()["reason"], "permission_denied");
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    for table in ["promotion_proposals", "promotion_state", "promotion_outbox"] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0,
            "missing ticket approval must not change {table}"
        );
    }

    // A fresh request with authorized approval admits the same ticket and gates.
    v["correlation_id"] = json!("2".repeat(32));
    v["approval_ref"] = json!("artifact:approval");
    let admitted = k
        .promotion_request(c, wire::encode(&v).unwrap(), authority)
        .await
        .unwrap();
    assert_eq!(
        wire::decode(&admitted).unwrap()["result"]["state"],
        "proposed"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_proposals", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn ticket_union_approval_request_binding_and_compatibility_are_independent() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    let mut c = caller();
    c.ticket = Some(TicketLink {
        ticket_id: "e".repeat(32),
        revision: 1,
        evidence_ref: "artifact:done".into(),
    });
    let mut v = propose(&target, "1");
    v["approval_ref"] = json!("artifact:approval");
    let mut game = v["gates"][0].clone();
    game["kind"] = json!("headless_game");
    game["suite"] = json!("game-v1");
    v["gates"].as_array_mut().unwrap().push(game);
    let run = |v: Value, c: PromotionCaller, compatible: bool| {
        let k = k.clone();
        async move {
            wire::decode(
                &k.promotion_request(
                    c,
                    wire::encode(&v).unwrap(),
                    Arc::new(ArtifactAuthority {
                        compatible,
                        approved_id: "3".repeat(32),
                    }),
                )
                .await
                .unwrap(),
            )
            .unwrap()
        }
    };
    assert_eq!(
        run(v.clone(), c.clone(), true).await["error"]["code"],
        "permission_denied"
    );
    v["correlation_id"] = json!("2".repeat(32));
    assert_eq!(
        run(v.clone(), c.clone(), false).await["error"]["code"],
        "permission_denied"
    );
    v["correlation_id"] = json!("3".repeat(32));
    assert_eq!(run(v, c, true).await["result"]["state"], "proposed");
}
#[tokio::test]
async fn admitted_audit_links_verified_build_gate_and_ticket_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    request(&k, caller(), &propose(&target, "1")).await;
    let audit = k.audit().await.unwrap();
    let record = audit.last().unwrap();
    assert_eq!(record["policy_revision"], "a".repeat(32));
    assert_eq!(
        record["evidence_refs"],
        json!(["artifact:build", "artifact:replay"])
    );
    assert_eq!(record["proposal_id"].as_str().unwrap().len(), 32);
}
#[tokio::test]
async fn proposal_faults_leave_no_partial_receipt_or_transition_after_restart() {
    for table in ["promotion_proposals", "promotion_receipts", "audit"] {
        let dir = tempfile::tempdir().unwrap();
        let (k, hub, target) = setup(dir.path()).await;
        let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
        let before = k.audit().await.unwrap();
        db.execute_batch(&format!("CREATE TRIGGER injected BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT,'injected'); END;")).unwrap();
        let input = wire::encode(&propose(&target, "1")).unwrap();
        assert!(
            k.promotion_request(caller(), input.clone(), Arc::new(FixtureAuthority),)
                .await
                .is_err()
        );
        drop(k);
        let k = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
        for retained in [
            "promotion_proposals",
            "promotion_receipts",
            "promotion_state",
            "promotion_outbox",
        ] {
            assert_eq!(
                db.query_row(&format!("SELECT count(*) FROM {retained}"), [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                0,
                "fault={table}, retained={retained}"
            );
        }
        assert_eq!(k.audit().await.unwrap(), before);
        db.execute_batch("DROP TRIGGER injected").unwrap();
        let receipt = k
            .promotion_request(caller(), input.clone(), Arc::new(FixtureAuthority))
            .await
            .unwrap();
        let stored: (Vec<u8>, Vec<u8>) = db
            .query_row("SELECT input,response FROM promotion_receipts", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(stored, (input.clone(), receipt.clone()));
        assert_eq!(
            k.promotion_request(caller(), input, Arc::new(FixtureAuthority),)
                .await
                .unwrap(),
            receipt
        );
    }
}
#[tokio::test]
async fn independent_sqlite_connections_serialize_competing_and_identical_proposals() {
    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target) = setup(dir.path()).await;
    let other = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    let input = wire::encode(&propose(&target, "1")).unwrap();
    let (a, b) = tokio::join!(
        k.promotion_request(caller(), input.clone(), Arc::new(FixtureAuthority),),
        other.promotion_request(caller(), input, Arc::new(FixtureAuthority),)
    );
    assert_eq!(a.unwrap(), b.unwrap());
    let mut c = caller();
    c.actor = format!("coglet:{}", "2".repeat(64));
    assert_eq!(
        request(&other, c, &propose(&target, "1")).await["error"]["code"],
        "conflict"
    );
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_receipts", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_proposals", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    let mut c = caller();
    c.ticket = Some(TicketLink {
        ticket_id: "e".repeat(32),
        revision: 1,
        evidence_ref: "artifact:other".into(),
    });
    assert_eq!(
        request(&k, c, &propose(&target, "1")).await["error"]["code"],
        "conflict"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_receipts", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
}
struct RevocableArtifacts(Arc<std::sync::atomic::AtomicBool>);
impl GateAuthority for RevocableArtifacts {
    fn verify(&self, _: &GateReport, _: &GateBinding) -> coglet_hub::Result<()> {
        if self.0.load(std::sync::atomic::Ordering::SeqCst) {
            Ok(())
        } else {
            Err(coglet_hub::Error::Denied)
        }
    }
}
impl PromotionAuthority for RevocableArtifacts {
    fn executable_policy(
        &self,
        _: &GateBinding,
        _: &BuiltCandidate,
        files: &BTreeMap<String, String>,
    ) -> coglet_hub::Result<()> {
        // Exact fixture allowlist only: this is not a production ABI policy.
        if files == &fixture_files() {
            Ok(())
        } else {
            Err(coglet_hub::Error::Invalid)
        }
    }
    fn now_ms(&self) -> coglet_hub::Result<u64> {
        Ok(10)
    }
    fn authorize(&self, c: &PromotionCaller, t: &str, o: &str) -> coglet_hub::Result<String> {
        FixtureAuthority.authorize(c, t, o)
    }
    fn built_candidate(&self, b: &GateBinding) -> coglet_hub::Result<BuiltCandidate> {
        FixtureAuthority.built_candidate(b)
    }
    fn compatibility(&self, b: &GateBinding, c: &BuiltCandidate) -> coglet_hub::Result<()> {
        FixtureAuthority.compatibility(b, c)
    }
    fn approval(
        &self,
        c: &PromotionCaller,
        b: &GateBinding,
        id: &str,
        r: &str,
    ) -> coglet_hub::Result<()> {
        FixtureAuthority.approval(c, b, id, r)
    }
    fn ticket(
        &self,
        c: &PromotionCaller,
        b: &GateBinding,
        t: &TicketLink,
        v: &Value,
        built: &BuiltCandidate,
    ) -> coglet_hub::Result<coglet_hub::kernel::promotion::TicketRules> {
        FixtureAuthority.ticket(c, b, t, v, built)
    }
}
#[tokio::test]
async fn artifact_revocation_during_boundary_preparation_rejects_without_outbox() {
    use coglet_hub::kernel::promotion::{BoundaryIntent, PromotionBoundary};
    struct Revoke(EndpointId, Arc<std::sync::atomic::AtomicBool>);
    impl PromotionBoundary for Revoke {
        fn prepare(&self, b: &GateBinding, g: u64) -> coglet_hub::Result<BoundaryIntent> {
            self.1.store(false, std::sync::atomic::Ordering::SeqCst);
            assert_eq!(self.0, SecretKey::from_bytes(&[42; 32]).public());
            Ok(fixture_intent(b, g))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target, device_key) = setup_dispatch(dir.path()).await;
    let p = request(&k, caller(), &propose(&target, "1")).await;
    let flag = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let v = json!({"version":"0.1","op":"promote","correlation_id":"2".repeat(32),"coglet":target,
        "proposal_id":p["result"]["proposal_id"],"expected_generation":0});
    assert_eq!(
        request(&k, caller(), &v).await["result"]["state"],
        "activating"
    );
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    let (router, peer, session) = connect_dispatch(&k, device_key).await;
    assert!(
        k.dispatch_promotion(
            &target,
            &unsigned_operation(&db),
            session,
            Arc::new(RevocableArtifacts(flag.clone())),
            Arc::new(Revoke(hub, flag)),
        )
        .await
        .is_err()
    );
    peer.close().await;
    router.close().await;
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_outbox", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT state FROM promotion_state", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "activating"
    );
}
#[tokio::test]
async fn signed_matching_tree_still_requires_built_digest_and_executable_policy() {
    use coglet_hub::kernel::promotion::PromotionBoundary;
    struct AlteredTree(BTreeMap<String, String>);
    impl PromotionBoundary for AlteredTree {
        fn prepare(&self, b: &GateBinding, g: u64) -> coglet_hub::Result<BoundaryIntent> {
            let mut value = json!({"revision":b.candidate,"generation":g,"signature":"0".repeat(128),
                "files":self.0.iter().map(|(path,bytes)|json!({"path":path,"bytes":bytes})).collect::<Vec<_>>()});
            sign_fixture(&mut value, &SecretKey::from_bytes(&[42; 32]), &b.coglet);
            let patch = wire::encode(&value).unwrap();
            Ok(BoundaryIntent {
                sha256: hex::encode(Sha256::digest(&patch)),
                patch,
                base_files: BTreeMap::new(),
            })
        }
    }
    for kind in ["digest", "policy", "missing_executable"] {
        let dir = tempfile::tempdir().unwrap();
        let (k, _, target, device_key) = setup_dispatch(dir.path()).await;
        let mut files = fixture_files();
        if kind == "digest" {
            files.insert(
                "bin/step.wasm".into(),
                hex::encode(wat::parse_str("(module (func))").unwrap()),
            );
        } else {
            files.insert("other".into(), "00".into());
        }
        if kind == "missing_executable" {
            files.remove("bin/step.wasm");
        }
        let mut proposal = propose(&target, "1");
        let revision = code_tree_hash(&files).unwrap();
        proposal["candidate"] = json!(revision);
        proposal["gates"][0]["candidate"] = json!(revision);
        let p = request(&k, caller(), &proposal).await;
        assert_eq!(p["result"]["state"], "proposed");
        let v = json!({"version":"0.1","op":"promote","correlation_id":"2".repeat(32),"coglet":target,
            "proposal_id":p["result"]["proposal_id"],"expected_generation":0});
        assert_eq!(
            request(&k, caller(), &v).await["result"]["state"],
            "activating"
        );
        let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
        let (router, peer, session) = connect_dispatch(&k, device_key).await;
        assert!(
            k.dispatch_promotion(
                &target,
                &unsigned_operation(&db),
                session,
                Arc::new(FixtureAuthority),
                Arc::new(AlteredTree(files)),
            )
            .await
            .is_err(),
            "{kind}"
        );
        peer.close().await;
        router.close().await;
        assert_eq!(
            db.query_row("SELECT count(*) FROM promotion_outbox", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            db.query_row("SELECT generation FROM promotion_state", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "1"
        );
    }
}

#[tokio::test]
async fn proposal_receipt_is_exact_and_survives_restart_without_new_audit() {
    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target) = setup(dir.path()).await;
    let input = propose(&target, "1");
    let result = request(&k, caller(), &input).await;
    assert_eq!(result["result"]["state"], "proposed");
    let before = k.audit().await.unwrap();
    assert_eq!(request(&k, caller(), &input).await, result);
    assert_eq!(k.audit().await.unwrap(), before);
    drop(k);
    let k = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    assert_eq!(request(&k, caller(), &input).await, result);
    let mut conflicting = input.clone();
    conflicting["candidate"] = json!("c".repeat(64));
    assert_eq!(
        request(&k, caller(), &conflicting).await["error"]["code"],
        "conflict"
    );
    assert_eq!(request(&k, caller(), &input).await, result);
    assert_eq!(k.audit().await.unwrap(), before);
}
