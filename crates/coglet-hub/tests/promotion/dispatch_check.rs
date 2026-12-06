//! Trusted-local fixtures using signed patches and the real Store. No runtime.
use super::{signing_reservations::RecordingSigner, *};
use coglet_hub::{
    Error, Result,
    kernel::promotion::{PromotionBoundary, TicketRules},
};
use rusqlite::{Connection, params};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Fault {
    #[default]
    None,
    Gate,
    Expired,
    ExpiresDuringCheck,
    Build,
    Approval,
    Compatibility,
    Executable,
    ExecutableRevokedDuringArtifacts,
    Ticket,
    EmptyRevision,
    ProposeRevision,
    PromoteRevision,
}

#[derive(Default)]
struct DispatchFixtureAuthority {
    fault: Fault,
    propose_reads: AtomicUsize,
    promote_reads: AtomicUsize,
    time_reads: AtomicUsize,
    build_reads: AtomicUsize,
    writer_probe: Option<std::path::PathBuf>,
    refuse_after_claim: Option<std::path::PathBuf>,
    writer_probes: AtomicUsize,
}

impl DispatchFixtureAuthority {
    fn reject(&self, fault: Fault) -> Result<()> {
        if self.fault == fault {
            Err(Error::Denied)
        } else {
            Ok(())
        }
    }
}

impl GateAuthority for DispatchFixtureAuthority {
    fn verify(&self, _: &GateReport, _: &GateBinding) -> Result<()> {
        self.reject(Fault::Gate)
    }
}

impl PromotionAuthority for DispatchFixtureAuthority {
    fn now_ms(&self) -> Result<u64> {
        let previous = self.time_reads.fetch_add(1, Ordering::Relaxed);
        Ok(
            if self.fault == Fault::Expired
                || (self.fault == Fault::ExpiresDuringCheck && previous > 0)
            {
                101
            } else {
                10
            },
        )
    }

    fn authorize(&self, caller: &PromotionCaller, _: &str, operation: &str) -> Result<String> {
        if let Some(path) = &self.refuse_after_claim {
            let db = Connection::open(path)?;
            let claimed: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM promotion_dispatch_signing_v1)",
                [],
                |r| r.get(0),
            )?;
            if claimed {
                return Err(Error::Denied);
            }
        }
        let (counter, changed) = match operation {
            "propose" => (&self.propose_reads, Fault::ProposeRevision),
            "promote" => (&self.promote_reads, Fault::PromoteRevision),
            _ => return Err(Error::Denied),
        };
        assert_eq!(caller, &scoped_caller(operation == "propose"));
        let previous = counter.fetch_add(1, Ordering::Relaxed);
        if matches!(self.fault, Fault::EmptyRevision) {
            return Ok(String::new());
        }
        Ok(if previous > 0 && self.reject(changed).is_err() {
            "v2"
        } else {
            "v1"
        }
        .into())
    }

    fn built_candidate(&self, binding: &GateBinding) -> Result<BuiltCandidate> {
        self.build_reads.fetch_add(1, Ordering::Relaxed);
        let mut built = FixtureAuthority.built_candidate(binding)?;
        if matches!(self.fault, Fault::Build) {
            built.signature_ref = "artifact:other-build".into();
        }
        Ok(built)
    }

    fn approval(
        &self,
        caller: &PromotionCaller,
        _: &GateBinding,
        id: &str,
        reference: &str,
    ) -> Result<()> {
        assert_eq!(caller.actor, super::caller().actor);
        assert_eq!(id, "1".repeat(32));
        assert_eq!(reference, "artifact:approval");
        self.reject(Fault::Approval)
    }

    fn compatibility(&self, _: &GateBinding, _: &BuiltCandidate) -> Result<()> {
        self.reject(Fault::Compatibility)
    }

    fn executable_policy(
        &self,
        binding: &GateBinding,
        built: &BuiltCandidate,
        files: &BTreeMap<String, String>,
    ) -> Result<()> {
        FixtureAuthority.executable_policy(binding, built, files)?;
        if let Some(path) = &self.writer_probe {
            let mut db = Connection::open(path).unwrap();
            db.busy_timeout(Duration::ZERO).unwrap();
            assert!(matches!(
                db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate),
                Err(rusqlite::Error::SqliteFailure(error, _))
                    if error.code == rusqlite::ErrorCode::DatabaseBusy
            ));
            self.writer_probes.fetch_add(1, Ordering::Relaxed);
        }
        if self.build_reads.load(Ordering::Relaxed) > 1 {
            self.reject(Fault::ExecutableRevokedDuringArtifacts)?;
        }
        self.reject(Fault::Executable)
    }

    fn ticket(
        &self,
        caller: &PromotionCaller,
        _: &GateBinding,
        ticket: &TicketLink,
        proposal: &Value,
        _: &BuiltCandidate,
    ) -> Result<TicketRules> {
        assert_eq!(caller.actor, super::caller().actor);
        assert_eq!(ticket.ticket_id, "3".repeat(32));
        assert_eq!(proposal["correlation_id"], "1".repeat(32));
        self.reject(Fault::Ticket)?;
        Ok(TicketRules {
            required: vec![],
            human_approval: true,
        })
    }
}

fn scoped_caller(proposing: bool) -> PromotionCaller {
    let mut scope = caller();
    if !proposing {
        scope.actor = format!("coglet:{}", "2".repeat(64));
    }
    scope.ticket = Some(TicketLink {
        ticket_id: if proposing { "3" } else { "4" }.repeat(32),
        revision: 1,
        evidence_ref: "artifact:ticket".into(),
    });
    scope
}

const COGLET_SEED: [u8; 32] = [44; 32];

struct Admitted {
    k: Kernel,
    dir: tempfile::TempDir,
    db: Connection,
    hub: EndpointId,
    target: String,
    device: EndpointId,
    device_key: SecretKey,
    operation: String,
    signer: Arc<RecordingSigner>,
}

impl Admitted {
    async fn new(installed: bool) -> Self {
        let f = Self::unsigned(installed).await;
        let (router, peer, session) = connect_dispatch(&f.k, f.device_key.clone()).await;
        if installed {
            // This legacy component has NO real receiver basis. It must no
            // longer open a NEW signing path. Seed explicitly historical SQL
            // custody below solely to retain differential observer/parser tests.
            assert!(matches!(
                f.k.dispatch_promotion(
                    &f.target,
                    &f.operation,
                    session,
                    Arc::new(DispatchFixtureAuthority::default()),
                    f.signer.clone()
                )
                .await,
                Err(Error::Denied)
            ));
            assert!(f.signer.generations.lock().unwrap().is_empty());
            f.seed_historical_differential();
        } else {
            // The handler refuses receipt, but initial dispatch signs and retains the attempt.
            assert!(
                f.k.dispatch_promotion(
                    &f.target,
                    &f.operation,
                    session,
                    Arc::new(DispatchFixtureAuthority::default()),
                    f.signer.clone()
                )
                .await
                .is_err()
            );
        }
        assert_eq!(
            f.db.query_row(
                "SELECT count(*) FROM promotion_dispatch_attempts",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap(),
            1
        );
        peer.close().await;
        router.close().await;
        f
    }

    /// Synthetic historical component custody, NOT native dispatch evidence.
    /// Production cannot invoke this helper, forge a receiver witness or bypass
    /// the new-effect guard. Historical observation must stay receiver-I/O-free.
    fn seed_historical_differential(&self) {
        let (proposal, generation, actor, context, bytes): (String, String, String, String, Vec<u8>) =
            self.db.query_row("SELECT proposal,generation,actor,context,intent FROM promotion_unsigned_intents_v1 WHERE operation_id=?1",
                [&self.operation], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap();
        let mut intent = wire::decode(&bytes).unwrap();
        let b = &intent["binding"];
        let text = |key: &str| b[key].as_str().unwrap().to_owned();
        let binding = GateBinding {
            coglet: text("coglet"),
            repo: text("repo"),
            candidate: text("candidate"),
            base: Some(text("base")),
            policy_revision: text("policy_revision"),
            wasm_sha256: text("wasm_sha256"),
        };
        let signed = self
            .signer
            .prepare(&binding, generation.parse().unwrap())
            .unwrap();
        intent["domain"] = json!("coglet.promotion.dispatch-signed/v1");
        intent["intent"] =
            json!({"method":"manage.patch","sha256":signed.sha256,"size":signed.patch.len()});
        let bytes = wire::encode(&intent).unwrap();
        let promoter = scoped_caller(false);
        let request = json!({"method":"manage.patch","target":self.target,"correlation_id":self.operation,
            "timeout_ms":5000,"context":{"actor":promoter.actor,"ticket":promoter.ticket.unwrap().ticket_id},
            "params":{"size":signed.patch.len(),"sha256":signed.sha256}});
        let tx = self.db.unchecked_transaction().unwrap();
        tx.execute(
            "INSERT INTO promotion_dispatch_signing_v1 VALUES(?1)",
            [&self.operation],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO promotion_outbox VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                self.operation,
                self.target,
                proposal,
                generation,
                actor,
                context,
                bytes,
                signed.patch
            ],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO promotion_outbox_bases VALUES(?1,?2)",
            params![
                self.operation,
                serde_json::to_vec(&signed.base_files).unwrap()
            ],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO promotion_outbox_commitments VALUES(?1,?2)",
            params![self.operation, &Sha256::digest(&bytes)[..]],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO promotion_dispatch_attempts VALUES(?1,?2,?3)",
            params![
                self.operation,
                wire::encode(&request).unwrap(),
                signed.sha256
            ],
        )
        .unwrap();
        tx.commit().unwrap();
    }

    async fn unsigned(installed: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let device_key = SecretKey::generate();
        let (k, hub, target) = setup_with_device(
            dir.path(),
            &SecretKey::from_bytes(&COGLET_SEED),
            &["manage.patch"],
            device_key.public(),
        )
        .await;
        let db = Connection::open(dir.path().join("kernel.db")).unwrap();
        let mut proposal = propose(&target, "1");
        proposal["approval_ref"] = json!("artifact:approval");
        let mut signer = RecordingSigner::default();
        let prior = if installed {
            signer.base_files = fixture_files();
            signer.base_files.insert("old.txt".into(), "61".into());
            let base = code_tree_hash(&signer.base_files).unwrap();
            db.execute(
                "INSERT INTO promotion_state VALUES(?1,'7',?2,NULL,'stable')",
                params![target, base],
            )
            .unwrap();
            proposal["base"] = json!(base);
            proposal["gates"][0]["base"] = json!(base);
            7
        } else {
            0
        };
        proposal["expected_generation"] = json!(prior);
        let signer = Arc::new(signer);
        let authority = Arc::new(DispatchFixtureAuthority::default());
        let p = k
            .promotion_request(
                scoped_caller(true),
                wire::encode(&proposal).unwrap(),
                authority,
            )
            .await
            .unwrap();
        let p = wire::decode(&p).unwrap();
        assert_eq!(p["result"]["state"], "proposed", "{p}");
        let promote = json!({"version":"0.1","op":"promote","correlation_id":"2".repeat(32),
            "coglet":target,"proposal_id":p["result"]["proposal_id"],"expected_generation":prior});
        let p = k
            .promotion_request(
                scoped_caller(false),
                wire::encode(&promote).unwrap(),
                Arc::new(DispatchFixtureAuthority::default()),
            )
            .await
            .unwrap();
        let p = wire::decode(&p).unwrap();
        assert_eq!(p["result"]["state"], "activating", "{p}");
        let operation = unsigned_operation(&db);
        assert!(signer.generations.lock().unwrap().is_empty());
        let device: String = db
            .query_row(
                "SELECT json_extract(config,'$.device') FROM registry",
                [],
                |r| r.get(0),
            )
            .unwrap();
        Self {
            k,
            dir,
            db,
            hub,
            target,
            device: device.parse().unwrap(),
            device_key,
            operation,
            signer,
        }
    }

    async fn check(&self, fault: Fault) -> Result<()> {
        self.k
            .check_promotion_dispatch(
                &self.target,
                &self.operation,
                self.device,
                Arc::new(DispatchFixtureAuthority {
                    fault,
                    ..Default::default()
                }),
            )
            .await
    }
}

#[tokio::test]
async fn post_claim_authority_refusal_precedes_signer_and_keeps_one_shot_burned() {
    // Component-only original authorization changes at the committed claim cut.
    // This exercises the new recheck point; not a native receiver/ticket race.
    let f = Admitted::unsigned(false).await;
    let (router, peer, session) = connect_dispatch(&f.k, f.device_key.clone()).await;
    let authority = Arc::new(DispatchFixtureAuthority {
        refuse_after_claim: Some(f.dir.path().join("kernel.db")),
        ..Default::default()
    });
    assert!(matches!(
        f.k.dispatch_promotion(
            &f.target,
            &f.operation,
            session,
            authority,
            f.signer.clone()
        )
        .await,
        Err(Error::Denied)
    ));
    assert!(f.signer.generations.lock().unwrap().is_empty());
    for (table, expected) in [
        ("promotion_dispatch_signing_v1", 1_i64),
        ("promotion_dispatch_attempts", 0),
        ("promotion_outbox", 0),
    ] {
        assert_eq!(
            f.db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            expected
        );
    }
    peer.close().await;
    router.close().await;
}

#[tokio::test]
async fn dispatch_revalidates_original_artifacts_and_contexts_before_signing() {
    let f = Admitted::unsigned(false).await;
    let (router, peer, session) = connect_dispatch(&f.k, f.device_key.clone()).await;
    assert!(matches!(
        f.check(Fault::None).await,
        Err(Error::Unavailable)
    ));
    for fault in [
        Fault::Gate,
        Fault::Expired,
        Fault::ExpiresDuringCheck,
        Fault::Build,
        Fault::Approval,
        Fault::Compatibility,
        Fault::Ticket,
        Fault::EmptyRevision,
        Fault::ProposeRevision,
        Fault::PromoteRevision,
    ] {
        assert!(
            f.k.dispatch_promotion(
                &f.target,
                &f.operation,
                session.clone(),
                Arc::new(DispatchFixtureAuthority {
                    fault,
                    ..Default::default()
                }),
                f.signer.clone(),
            )
            .await
            .is_err(),
            "{fault:?}"
        );
        assert!(f.signer.generations.lock().unwrap().is_empty(), "{fault:?}");
    }
    let promoter = scoped_caller(false);
    f.k.end_ticket(&promoter.actor, &promoter.ticket.unwrap().ticket_id)
        .await
        .unwrap();
    assert!(
        f.k.dispatch_promotion(
            &f.target,
            &f.operation,
            session,
            Arc::new(DispatchFixtureAuthority::default()),
            f.signer.clone(),
        )
        .await
        .is_err()
    );
    assert!(f.signer.generations.lock().unwrap().is_empty());
    assert_eq!(
        f.db.query_row(
            "SELECT count(*) FROM promotion_dispatch_signing_v1",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap(),
        0
    );
    peer.close().await;
    router.close().await;
}

#[tokio::test]
async fn dispatch_check_is_observational_and_exact_after_reopen_with_initial_or_differential_patch()
{
    for installed in [false, true] {
        let mut f = Admitted::new(installed).await;
        let version = || {
            f.db.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        let before = version();
        let audit = f.k.audit().await.unwrap();
        f.check(Fault::None).await.unwrap();
        assert!(f.check(Fault::Expired).await.is_err());
        assert_eq!(f.k.audit().await.unwrap(), audit);
        assert_eq!(version(), before);
        assert_eq!(
            *f.signer.generations.lock().unwrap(),
            [if installed { 8 } else { 1 }]
        );
        let original = f.k;
        drop(original);
        f.k = Kernel::open(f.dir.path(), f.hub, Arc::new(|| Some(1))).unwrap();
        f.check(Fault::None).await.unwrap();
        // A real refused promote with a new ID burns a higher value first.
        let bytes =
            f.db.query_row(
                "SELECT input FROM promotion_signing_reservations",
                [],
                |r| r.get::<_, Vec<u8>>(0),
            )
            .unwrap();
        let mut promote = wire::decode(&bytes).unwrap();
        promote["correlation_id"] = json!("5".repeat(32));
        let reply =
            f.k.promotion_request(
                scoped_caller(false),
                wire::encode(&promote).unwrap(),
                Arc::new(FixtureAuthority),
            )
            .await
            .unwrap();
        assert_eq!(wire::decode(&reply).unwrap()["ok"], false);
        assert_eq!(
            f.db.query_row(
                "SELECT generation FROM promotion_signing_watermarks",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            if installed { "9" } else { "2" }
        );
        f.check(Fault::None).await.unwrap();
        assert_eq!(
            *f.signer.generations.lock().unwrap(),
            [if installed { 8 } else { 1 }]
        );
    }
}

#[tokio::test]
async fn dispatch_check_revalidates_each_fixture_authority_and_both_ticket_scopes() {
    let f = Admitted::new(false).await;
    f.check(Fault::None).await.unwrap();
    for fault in [
        Fault::Gate,
        Fault::Expired,
        Fault::ExpiresDuringCheck,
        Fault::Build,
        Fault::Approval,
        Fault::Compatibility,
        Fault::Executable,
        Fault::ExecutableRevokedDuringArtifacts,
        Fault::Ticket,
        Fault::EmptyRevision,
        Fault::ProposeRevision,
        Fault::PromoteRevision,
    ] {
        assert!(f.check(fault).await.is_err(), "{fault:?}");
    }
    for proposing in [true, false] {
        let caller = scoped_caller(proposing);
        f.k.end_ticket(&caller.actor, &caller.ticket.unwrap().ticket_id)
            .await
            .unwrap();
        assert!(f.check(Fault::None).await.is_err());
        f.db.execute("DELETE FROM ended_tickets", []).unwrap();
        f.check(Fault::None).await.unwrap();
    }
}

#[tokio::test]
async fn dispatch_check_holds_the_store_writer_through_executable_validation() {
    let f = Admitted::new(true).await;
    let probe = Arc::new(DispatchFixtureAuthority {
        writer_probe: Some(f.dir.path().join("kernel.db")),
        ..Default::default()
    });
    f.k.check_promotion_dispatch(&f.target, &f.operation, f.device, probe.clone())
        .await
        .unwrap();
    assert_eq!(probe.writer_probes.load(Ordering::Relaxed), 2);
    // The independent connection can write immediately after the check.
    f.db.execute("UPDATE promotion_state SET state='stable'", [])
        .unwrap();
    assert!(f.check(Fault::None).await.is_err());
}

#[tokio::test]
async fn dispatch_check_requires_exact_target_operation_and_current_grants() {
    let f = Admitted::new(false).await;
    f.check(Fault::None).await.unwrap();
    let wrong_device = SecretKey::generate().public();
    for (target, operation, device) in [
        (f.target.clone(), f.operation.clone(), wrong_device),
        (
            format!("coglet:{wrong_device}"),
            f.operation.clone(),
            f.device,
        ),
        (f.target.clone(), "0".repeat(32), f.device),
        ("invalid".into(), f.operation.clone(), f.device),
        (f.target.clone(), "A".repeat(32), f.device),
    ] {
        assert!(
            f.k.check_promotion_dispatch(
                &target,
                &operation,
                device,
                Arc::new(DispatchFixtureAuthority::default())
            )
            .await
            .is_err()
        );
    }
    let enrollment =
        coglet_proto::authority::Authority::open(f.dir.path().join("kernel.db")).unwrap();
    enrollment.revoke_delegation(f.hub, &f.target).unwrap();
    assert!(f.check(Fault::None).await.is_err());

    let f = Admitted::new(false).await;
    let enrollment =
        coglet_proto::authority::Authority::open(f.dir.path().join("kernel.db")).unwrap();
    enrollment.revoke_peer(f.device).unwrap();
    assert!(f.check(Fault::None).await.is_err());
}

#[tokio::test]
async fn dispatch_check_rejects_a_different_valid_delegation_at_the_same_generation() {
    // Simulate corruption of Authority's retained row, bypassing its
    // replacement rules. A generation-only check accepts this signed proof.
    let f = Admitted::new(false).await;
    f.check(Fault::None).await.unwrap();
    let signed: String =
        f.db.query_row("SELECT signed FROM proto_delegations", [], |r| r.get(0))
            .unwrap();
    let mut signed: Value = serde_json::from_str(&signed).unwrap();
    signed["statement"]["expires"] = json!(999);
    let key = SecretKey::from_bytes(&COGLET_SEED);
    let signature = key.sign(&signing::preimage("delegation", &signed["statement"]).unwrap());
    signed["signature"] = json!(hex::encode(signature.to_bytes()));
    assert_eq!(
        f.db.execute(
            "UPDATE proto_delegations SET signed=?1",
            [serde_json::to_string(&signed).unwrap()],
        )
        .unwrap(),
        1
    );
    let enrollment =
        coglet_proto::authority::Authority::open(f.dir.path().join("kernel.db")).unwrap();
    enrollment
        .authorize_delegation(f.hub, f.device, &f.target, "manage.patch", || Some(1), 9)
        .unwrap();
    assert!(f.check(Fault::None).await.is_err());
}

#[tokio::test]
async fn dispatch_check_rejects_independent_sql_drift_and_missing_or_corrupt_custody() {
    for (trigger, drift) in [
        (
            "",
            "UPDATE registry SET config=json_set(config,'$.device', 'wrong')",
        ),
        (
            "",
            "UPDATE registry SET config=json_set(config,'$.delegation.statement.expires', 999)",
        ),
        ("", "UPDATE proto_grants SET generation='4'"),
        ("", "UPDATE proto_grants SET expires='1'"),
        ("", "UPDATE policy_current SET revision='other'"),
        (
            "policy_registry_no_update",
            "UPDATE policy_registry SET repo='repo:other'",
        ),
        (
            "policy_registry_no_update",
            "UPDATE policy_registry SET role='fast_loop'",
        ),
        (
            "policy_revision_no_update",
            "UPDATE policy_revisions SET document=x'00'",
        ),
        ("", "UPDATE promotion_state SET live_commit='different'"),
        ("", "UPDATE promotion_state SET state='stable'"),
        ("", "UPDATE promotion_state SET generation='0008'"),
        ("", "UPDATE promotion_state SET proposal=NULL"),
        ("", "UPDATE promotion_proposals SET state='proposed'"),
        (
            "promotion_proposals_immutable_input",
            "UPDATE promotion_proposals SET signature_ref='forged'",
        ),
        (
            "promotion_receipts_no_update",
            "UPDATE promotion_receipts SET response=x'00' WHERE actor LIKE 'coglet:222%'",
        ),
        (
            "promotion_signing_reservations_no_update",
            "UPDATE promotion_signing_reservations SET context='{}'",
        ),
        (
            "promotion_signing_reservations_no_delete",
            "DELETE FROM promotion_signing_reservations",
        ),
        ("", "UPDATE promotion_signing_watermarks SET generation='7'"),
        (
            "promotion_outbox_no_update",
            "UPDATE promotion_outbox SET actor='forged'",
        ),
        (
            "promotion_outbox_no_update",
            "UPDATE promotion_outbox SET bundle=zeroblob(length(bundle))",
        ),
        (
            "promotion_outbox_no_update",
            "UPDATE promotion_outbox SET intent=x'00'",
        ),
        (
            "promotion_outbox_bases_no_delete",
            "DELETE FROM promotion_outbox_bases",
        ),
        (
            "promotion_outbox_bases_no_update",
            "UPDATE promotion_outbox_bases SET files=cast('{}' AS BLOB)",
        ),
        (
            "promotion_outbox_commitments_no_delete",
            "DELETE FROM promotion_outbox_commitments",
        ),
    ] {
        let f = Admitted::new(true).await;
        f.check(Fault::None).await.unwrap();
        if !trigger.is_empty() {
            assert!(f.db.execute(drift, []).is_err(), "{drift}");
            f.db.execute_batch(&format!("DROP TRIGGER {trigger}"))
                .unwrap();
        }
        assert_eq!(f.db.execute(drift, []).unwrap(), 1, "{drift}");
        let version =
            f.db.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))
                .unwrap();
        assert!(f.check(Fault::None).await.is_err(), "{drift}");
        assert_eq!(
            f.db.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            version
        );
    }
}

#[tokio::test]
async fn dispatch_check_rejects_rehashed_patch_and_forged_original_scope() {
    for mutation in [
        "size",
        "signature",
        "wrong_hub",
        "wrong_target",
        "generation",
        "revision",
        "base",
        "tree",
        "original",
        "promote",
    ] {
        let f = Admitted::new(false).await;
        let (intent, bundle): (Vec<u8>, Vec<u8>) =
            f.db.query_row("SELECT intent,bundle FROM promotion_outbox", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        let mut intent = wire::decode(&intent).unwrap();
        let mut patch = wire::decode(&bundle).unwrap();
        // Simulate bypassing both local immutability triggers and the intent
        // commitment. Independent receipts, reservation and signature still bind.
        match mutation {
            "size" => intent["intent"]["size"] = json!(1),
            "signature" => patch["signature"] = json!("00".repeat(64)),
            "wrong_hub" => {
                let other = SecretKey::from_bytes(&[43; 32]);
                sign_fixture(&mut patch, &other, &f.target);
                Patch::from_value(patch.clone())
                    .unwrap()
                    .verify(&other.public().to_string(), &f.target)
                    .unwrap();
            }
            "wrong_target" => {
                let other = format!("coglet:{}", "0".repeat(64));
                sign_fixture(&mut patch, &SecretKey::from_bytes(&[42; 32]), &other);
                Patch::from_value(patch.clone())
                    .unwrap()
                    .verify(&f.hub.to_string(), &other)
                    .unwrap();
            }
            "generation" => {
                patch["generation"] = json!(2);
                sign_fixture(&mut patch, &SecretKey::from_bytes(&[42; 32]), &f.target);
            }
            "revision" => {
                patch["revision"] = json!("0".repeat(64));
                sign_fixture(&mut patch, &SecretKey::from_bytes(&[42; 32]), &f.target);
            }
            "base" => {
                patch["base"] = json!("0".repeat(64));
                sign_fixture(&mut patch, &SecretKey::from_bytes(&[42; 32]), &f.target);
            }
            "tree" => {
                patch["files"][0]["bytes"] = json!("00");
                sign_fixture(&mut patch, &SecretKey::from_bytes(&[42; 32]), &f.target);
            }
            "original" => {
                intent["proposal_request"]["correlation_id"] = json!("9".repeat(32));
                f.db.execute_batch("DROP TRIGGER promotion_proposals_immutable_input")
                    .unwrap();
                f.db.execute(
                    "UPDATE promotion_proposals SET input=?1",
                    [wire::encode(&intent["proposal_request"]).unwrap()],
                )
                .unwrap();
            }
            "promote" => {
                intent["promote_request"]["correlation_id"] = json!("9".repeat(32));
                f.db.execute_batch("DROP TRIGGER promotion_signing_reservations_no_update")
                    .unwrap();
                f.db.execute(
                    "UPDATE promotion_signing_reservations SET request_id=?1,input=?2",
                    params![
                        "9".repeat(32),
                        wire::encode(&intent["promote_request"]).unwrap()
                    ],
                )
                .unwrap();
            }
            _ => unreachable!(),
        }
        let bundle = wire::encode(&patch).unwrap();
        if mutation != "size" {
            intent["intent"]["size"] = json!(bundle.len());
        }
        intent["intent"]["sha256"] = json!(hex::encode(Sha256::digest(&bundle)));
        let intent = wire::encode(&intent).unwrap();
        f.db.execute_batch(
            "DROP TRIGGER promotion_outbox_no_update;
            DROP TRIGGER promotion_outbox_commitments_no_update",
        )
        .unwrap();
        f.db.execute(
            "UPDATE promotion_outbox SET intent=?1,bundle=?2",
            params![intent, bundle],
        )
        .unwrap();
        f.db.execute(
            "UPDATE promotion_outbox_commitments SET intent_sha256=?1",
            [&Sha256::digest(&intent)[..]],
        )
        .unwrap();
        assert!(f.check(Fault::None).await.is_err(), "{mutation}");
    }
}

#[tokio::test]
async fn dispatch_check_rejects_corrupt_base_file_even_when_the_patch_deletes_it() {
    let f = Admitted::new(true).await;
    f.check(Fault::None).await.unwrap();
    let (base, bundle): (Vec<u8>, Vec<u8>) = f.db.query_row(
        "SELECT files,bundle FROM promotion_outbox_bases JOIN promotion_outbox USING(operation_id)",
        [], |r| Ok((r.get(0)?, r.get(1)?)),
    ).unwrap();
    let mut files: BTreeMap<String, String> = serde_json::from_slice(&base).unwrap();
    let patch = Patch::decode(&bundle).unwrap();
    assert_eq!(patch.value()["files"], json!([{"path":"old.txt"}]));
    assert_eq!(
        files.insert("old.txt".into(), "62".into()).as_deref(),
        Some("61")
    );
    assert_ne!(code_tree_hash(&files).unwrap(), patch.value()["base"]);
    f.db.execute_batch("DROP TRIGGER promotion_outbox_bases_no_update")
        .unwrap();
    f.db.execute(
        "UPDATE promotion_outbox_bases SET files=?1",
        [serde_json::to_vec(&files).unwrap()],
    )
    .unwrap();
    let authority = Arc::new(DispatchFixtureAuthority::default());
    assert!(matches!(
        f.k.check_promotion_dispatch(&f.target, &f.operation, f.device, authority.clone())
            .await,
        Err(Error::Denied)
    ));
    // The original artifact checks passed. The resulting tree would have
    // matched if the check had only hashed it after applying the deletion.
    assert_eq!(authority.build_reads.load(Ordering::Relaxed), 1);
    files.remove("old.txt").unwrap();
    assert_eq!(code_tree_hash(&files).unwrap(), patch.value()["revision"]);
}

#[tokio::test]
async fn dispatch_check_requires_a_current_nondecreasing_device_clock() {
    let mut f = Admitted::new(false).await;
    for (final_now, allowed) in [
        (Some(2), true),
        (Some(999), true),
        (Some(1), false),
        (None, false),
        (Some(1000), false),
    ] {
        let reads = Arc::new(AtomicUsize::new(0));
        let samples = reads.clone();
        f.k = Kernel::open(
            f.dir.path(),
            f.hub,
            Arc::new(move || match samples.fetch_add(1, Ordering::Relaxed) {
                0 => Some(2),
                1 => final_now,
                _ => panic!("unexpected device clock read"),
            }),
        )
        .unwrap();
        assert_eq!(f.check(Fault::None).await.is_ok(), allowed, "{final_now:?}");
        assert_eq!(reads.load(Ordering::Relaxed), 2);
    }
}
