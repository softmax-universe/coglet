//! Fixture authorities prove local storage admission, never native qualification.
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

fn fixture_files() -> BTreeMap<String, String> {
    BTreeMap::from([(
        "bin/step.wasm".into(),
        hex::encode(wat::parse_str("(module)").unwrap()),
    )])
}
fn fixture_revision() -> String {
    code_tree_hash(&fixture_files()).unwrap()
}
fn fixture_wasm_hash() -> String {
    hex::encode(Sha256::digest(
        hex::decode(&fixture_files()["bin/step.wasm"]).unwrap(),
    ))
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
        k.promotion_request(caller(), bytes.clone(), Arc::new(FixtureAuthority), None)
            .await
            .is_err()
    );
    assert_eq!(k.audit().await.unwrap(), before);
    db.execute_batch("DROP TRIGGER fail_rejection").unwrap();
    let receipt = k
        .promotion_request(caller(), bytes.clone(), Arc::new(FixtureAuthority), None)
        .await
        .unwrap();
    assert_eq!(wire::decode(&receipt).unwrap()["error"]["code"], "conflict");
    drop(k);
    let k = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    let before = k.audit().await.unwrap();
    assert_eq!(
        k.promotion_request(caller(), bytes, Arc::new(FixtureAuthority), None)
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
async fn absent_boundary_and_generation_overflow_leave_proposal_unactivated() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    let p = request(&k, caller(), &propose(&target, "1")).await;
    let mut v = json!({"version":"0.1","op":"promote","correlation_id":"2".repeat(32),"coglet":target,
        "proposal_id":p["result"]["proposal_id"],"expected_generation":0});
    assert_eq!(
        request(&k, caller(), &v).await["error"]["code"],
        "unavailable"
    );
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
    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target) = setup(dir.path()).await;
    let p = request(&k, caller(), &propose(&target, "1")).await;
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
        let v = json!({"version":"0.1","op":"promote","correlation_id":id.repeat(32),"coglet":target,
            "proposal_id":p["result"]["proposal_id"],"expected_generation":0});
        let receipt = k
            .promotion_request(
                caller(),
                wire::encode(&v).unwrap(),
                Arc::new(FixtureAuthority),
                Some(Arc::new(InvalidBoundary(hub, field))),
            )
            .await
            .unwrap();
        assert_eq!(
            wire::decode(&receipt).unwrap()["error"]["code"],
            if matches!(field, "signature" | "router" | "coglet") {
                "unauthenticated"
            } else {
                "invalid_argument"
            },
            "{field}"
        );
    }
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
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
        "0"
    );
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
async fn shared_authority_storage_fault_does_not_consume_request_id() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _, target) = setup(dir.path()).await;
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    db.execute_batch("ALTER TABLE proto_grants RENAME TO saved_grants")
        .unwrap();
    let input = wire::encode(&propose(&target, "1")).unwrap();
    let before = k.audit().await.unwrap();
    assert!(
        k.promotion_request(caller(), input.clone(), Arc::new(FixtureAuthority), None)
            .await
            .is_err()
    );
    assert_eq!(k.audit().await.unwrap(), before);
    db.execute_batch("ALTER TABLE saved_grants RENAME TO proto_grants")
        .unwrap();
    let reply = k
        .promotion_request(caller(), input, Arc::new(FixtureAuthority), None)
        .await
        .unwrap();
    assert_eq!(wire::decode(&reply).unwrap()["result"]["state"], "proposed");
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
        .promotion_request(caller(), bytes, authority, None)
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
async fn promote_admits_one_exact_outbox_intent_without_claiming_activation() {
    use coglet_hub::kernel::promotion::{BoundaryIntent, PromotionBoundary};
    struct FixtureBoundary(EndpointId);
    impl PromotionBoundary for FixtureBoundary {
        fn prepare(&self, b: &GateBinding, g: u64) -> coglet_hub::Result<BoundaryIntent> {
            assert_eq!(self.0, SecretKey::from_bytes(&[42; 32]).public());
            Ok(fixture_intent(b, g))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let (k, hub, target) = setup(dir.path()).await;
    let p = request(&k, caller(), &propose(&target, "1")).await;
    let v = json!({"version":"0.1","op":"promote","correlation_id":"2".repeat(32),"coglet":target,
        "proposal_id":p["result"]["proposal_id"],"expected_generation":0});
    let input = wire::encode(&v).unwrap();
    let adapter = Arc::new(FixtureBoundary(hub));
    let fault_db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    let before = k.audit().await.unwrap();
    for table in ["promotion_outbox", "promotion_receipts", "audit"] {
        fault_db.execute_batch(&format!("CREATE TRIGGER fail_promote BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT,'fault'); END;")).unwrap();
        assert!(
            k.promotion_request(
                caller(),
                input.clone(),
                Arc::new(FixtureAuthority),
                Some(adapter.clone())
            )
            .await
            .is_err()
        );
        assert_eq!(k.audit().await.unwrap(), before);
        assert_eq!(
            fault_db
                .query_row("SELECT count(*) FROM promotion_outbox", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            fault_db
                .query_row("SELECT state FROM promotion_state", [], |r| r
                    .get::<_, String>(0))
                .unwrap(),
            "proposed"
        );
        let recovered = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
        assert_eq!(recovered.audit().await.unwrap(), before);
        fault_db.execute_batch("DROP TRIGGER fail_promote").unwrap();
    }
    let receipt = k
        .promotion_request(
            caller(),
            input.clone(),
            Arc::new(FixtureAuthority),
            Some(adapter.clone()),
        )
        .await
        .unwrap();
    assert_eq!(
        wire::decode(&receipt).unwrap()["result"]["state"],
        "activating"
    );
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_outbox", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    let (metadata, bundle, operation_id): (Vec<u8>, Vec<u8>, String) = db
        .query_row(
            "SELECT intent,bundle,operation_id FROM promotion_outbox",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    let signed = Patch::decode(&bundle).unwrap();
    signed.verify(&hub.to_string(), &target).unwrap();
    assert_eq!(signed.value()["revision"], fixture_revision());
    assert_eq!(signed.value()["generation"], 1);
    assert!(signed.value().get("base").is_none());
    let metadata = wire::decode(&metadata).unwrap();
    assert!(metadata["intent"].get("bundle").is_none());
    assert_eq!(metadata["intent"]["method"], "manage.patch");
    assert_eq!(
        metadata["intent"]["sha256"],
        hex::encode(Sha256::digest(&bundle))
    );
    assert_eq!(metadata["intent"]["size"], bundle.len() as u64);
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
        db.query_row("SELECT bundle FROM promotion_outbox", [], |r| r
            .get::<_, Vec<u8>>(0))
            .unwrap(),
        bundle
    );
    drop(k);
    let k = Kernel::open(dir.path(), hub, Arc::new(|| Some(1))).unwrap();
    assert_eq!(
        k.promotion_request(caller(), input, Arc::new(FixtureAuthority), Some(adapter))
            .await
            .unwrap(),
        receipt
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM promotion_outbox", [], |r| r
            .get::<_, i64>(0))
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
        .promotion_request(
            c.clone(),
            wire::encode(&v).unwrap(),
            authority.clone(),
            None,
        )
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
        .promotion_request(c, wire::encode(&v).unwrap(), authority, None)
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
                    None,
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
            k.promotion_request(caller(), input.clone(), Arc::new(FixtureAuthority), None)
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
            .promotion_request(caller(), input.clone(), Arc::new(FixtureAuthority), None)
            .await
            .unwrap();
        let stored: (Vec<u8>, Vec<u8>) = db
            .query_row("SELECT input,response FROM promotion_receipts", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(stored, (input.clone(), receipt.clone()));
        assert_eq!(
            k.promotion_request(caller(), input, Arc::new(FixtureAuthority), None)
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
        k.promotion_request(caller(), input.clone(), Arc::new(FixtureAuthority), None),
        other.promotion_request(caller(), input, Arc::new(FixtureAuthority), None)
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
    let (k, hub, target) = setup(dir.path()).await;
    let p = request(&k, caller(), &propose(&target, "1")).await;
    let flag = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let v = json!({"version":"0.1","op":"promote","correlation_id":"2".repeat(32),"coglet":target,
        "proposal_id":p["result"]["proposal_id"],"expected_generation":0});
    let reply = k
        .promotion_request(
            caller(),
            wire::encode(&v).unwrap(),
            Arc::new(RevocableArtifacts(flag.clone())),
            Some(Arc::new(Revoke(hub, flag))),
        )
        .await
        .unwrap();
    assert_eq!(
        wire::decode(&reply).unwrap()["error"]["code"],
        "permission_denied"
    );
    let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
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
        let (k, _, target) = setup(dir.path()).await;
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
        let reply = k
            .promotion_request(
                caller(),
                wire::encode(&v).unwrap(),
                Arc::new(FixtureAuthority),
                Some(Arc::new(AlteredTree(files))),
            )
            .await
            .unwrap();
        assert_eq!(
            wire::decode(&reply).unwrap()["error"]["code"],
            "invalid_argument",
            "{kind}"
        );
        let db = rusqlite::Connection::open(dir.path().join("kernel.db")).unwrap();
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
            "0"
        );
    }
}

struct FixtureAuthority;
impl GateAuthority for FixtureAuthority {
    fn verify(&self, _: &GateReport, _: &GateBinding) -> coglet_hub::Result<()> {
        Ok(())
    }
}
impl PromotionAuthority for FixtureAuthority {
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
        Ok("grant-v1".into())
    }
    fn built_candidate(&self, _: &GateBinding) -> coglet_hub::Result<BuiltCandidate> {
        Ok(BuiltCandidate {
            wasm_sha256: fixture_wasm_hash(),
            signature_ref: "artifact:build".into(),
        })
    }
    fn approval(
        &self,
        _: &PromotionCaller,
        _: &GateBinding,
        _: &str,
        _: &str,
    ) -> coglet_hub::Result<()> {
        Err(coglet_hub::Error::Denied)
    }
    fn compatibility(&self, _: &GateBinding, _: &BuiltCandidate) -> coglet_hub::Result<()> {
        Ok(())
    }
    fn ticket(
        &self,
        _: &PromotionCaller,
        _: &GateBinding,
        _: &TicketLink,
        _: &Value,
        _: &BuiltCandidate,
    ) -> coglet_hub::Result<coglet_hub::kernel::promotion::TicketRules> {
        Ok(coglet_hub::kernel::promotion::TicketRules {
            required: vec![],
            human_approval: false,
        })
    }
}
async fn setup(root: &std::path::Path) -> (Kernel, EndpointId, String) {
    let hub = SecretKey::from_bytes(&[42; 32]).public();
    let device = SecretKey::generate().public();
    let key = SecretKey::generate();
    let target = format!("coglet:{}", key.public());
    let k = Kernel::open(root, hub, Arc::new(|| Some(1))).unwrap();
    k.open_window(Duration::from_secs(60)).await.unwrap();
    let invite = k
        .invite(
            device,
            Duration::from_secs(60),
            vec![Grant {
                method: "manage.patch".into(),
                target: Some(target.clone()),
                expires: 1000,
                generation: 3,
            }],
        )
        .await
        .unwrap();
    let context = RequestContext {
        peer: device,
        local: hub,
        deadline: tokio::time::Instant::now() + Duration::from_secs(5),
    };
    let reply = k
        .handle(
            context,
            json!({"method":"hub.enroll","target":null,"timeout_ms":1000,
        "correlation_id":"11".repeat(16),"params":{"offer":{"versions":["2.0"]},"invite":invite}}),
        )
        .await;
    assert_eq!(reply["type"], "reply");
    let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),"device":device.to_string(),
        "generation":9,"expires":1000,"methods":["manage.patch"]});
    let signature = key.sign(&signing::preimage("delegation", &statement).unwrap());
    k.register(Registration { coglet:target.clone(), device:device.to_string(), grant_generation:3,
        delegation:json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(signature.to_bytes())}),
        events:vec![], actions:vec![] }).await.unwrap();
    k.bind_policy_registry(&target, "application", "repo:game")
        .await
        .unwrap();
    k.install_policy(wire::encode(&policy(&target, "a")).unwrap(), None)
        .await
        .unwrap();
    (k, hub, target)
}
fn policy(target: &str, revision: &str) -> Value {
    json!({"version":"0.1","status":"DRAFT","coglet":target,"revision":revision.repeat(32),
        "control_role":"application","human_approval":false,
        "gates":[{"kind":"journal_replay","suite":"replay-v1","max_age_ms":100}],
        "probation":{"window_ms":1000,"health_interval_ms":10,"health_timeout_ms":100,
            "max_consecutive_failures":2,"max_step_failures":3,"max_budget_violations":1}})
}
fn caller() -> PromotionCaller {
    PromotionCaller {
        actor: format!("coglet:{}", "1".repeat(64)),
        ticket: None,
    }
}
fn propose(target: &str, id: &str) -> Value {
    json!({"version":"0.1","correlation_id":id.repeat(32),"op":"propose","coglet":target,
        "candidate":fixture_revision(),"base":null,"expected_generation":0,"policy_revision":"a".repeat(32),
        "gates":[{"kind":"journal_replay","suite":"replay-v1","candidate":fixture_revision(),"base":null,
            "policy_revision":"a".repeat(32),"checked_at_ms":1,"status":"passed","evidence_ref":"artifact:replay"}]})
}
async fn request(k: &Kernel, c: PromotionCaller, v: &Value) -> Value {
    wire::decode(
        &k.promotion_request(
            c,
            wire::encode(v).unwrap(),
            Arc::new(FixtureAuthority),
            None,
        )
        .await
        .unwrap(),
    )
    .unwrap()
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
