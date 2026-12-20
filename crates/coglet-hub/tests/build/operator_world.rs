//! Fresh-world/Operator component controls, not six-gate installed acceptance.
#![cfg(target_os = "linux")]
use coglet_hub::Store;
use coglet_hub::build::operator::{AuthorityEpoch, Operator, OperatorPin};
use coglet_hub::kernel::promotion::{GateAuthority, GateBinding, GateKind, PromotionAuthority};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
#[path = "../support/world_native.rs"]
mod native;
use native::{deployment, hash, suite};
#[tokio::test]
async fn native_world_operator_exact_build_rejection_and_immutable_custody() {
    let tools = deployment();
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("kernel.db");
    let mut store = Store::open(&database).unwrap();
    let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
    let clock = Arc::new(AtomicU64::new(100));
    let (peer, _other) = tokio::net::UnixStream::pair().unwrap();
    for (world, minimum, passed) in [("gridbot", 1, true), ("cartpole", 17, false)] {
        let (f, _protected) = native::live_build(
            world,
            &format!("coglet:{}", iroh::SecretKey::from_bytes(&[7; 32]).public()),
            &iroh::SecretKey::from_bytes(&[9; 32]).public().to_string(),
        );
        let candidate = f.builder.compile(&f.request).unwrap();
        let q = candidate
            .optimizer_build("repo:game", Some("11".repeat(32)), &"aa".repeat(16))
            .unwrap();
        let scope = q.scope().clone();
        let make_suite = || suite(tools.clone(), world, minimum);
        let ticket = coglet_hub::kernel::promotion::TicketLink {
            ticket_id: "f1".repeat(16),
            revision: 1,
            evidence_ref: "factory:result".into(),
        };
        let key = ed25519_dalek::SigningKey::from_bytes(&[67; 32]);
        let pin = OperatorPin {
            uid: unsafe { libc::geteuid() },
            actor: format!("hub:{}", iroh::SecretKey::from_bytes(&[8; 32]).public()),
            scope: scope.clone(),
            state_preservation: None,
            replay: make_suite().pin().unwrap(),
            ticket: Some(ticket.clone()),
            epoch: 1,
            expires_at_ms: 1000,
        };
        let operator = Operator::new(pin, key.verifying_key(), epoch.clone(), {
            let clock = clock.clone();
            Arc::new(move || Ok(clock.load(Ordering::SeqCst)))
        })
        .unwrap();
        let pending = operator
            .evaluate_world_pending_factory(&mut store, &peer, q, make_suite())
            .unwrap();
        let proposal = json!({"version":"0.1","op":"propose","correlation_id":"c2".repeat(16),
            "coglet":scope.coglet,"candidate":scope.candidate,"base":scope.base,"expected_generation":1,
            "policy_revision":scope.policy_revision,"gates":pending.reports().collect::<Vec<_>>()});
        let signed = coglet_hub::build::operator::sign_factory_result(
            &key,
            coglet_hub::build::operator::FactoryResult {
                ticket,
                scope: scope.clone(),
                proposal_sha256: hash(&coglet_proto::wire::encode(&proposal).unwrap()),
                epoch: 1,
                status: "done".into(),
                required: vec![],
                human_approval: false,
            },
        )
        .unwrap();
        let authority = pending.with_factory_result(&proposal, &signed).unwrap();
        assert_eq!(authority.report().kind, GateKind::HeadlessGame);
        assert_eq!(
            authority.report().status,
            if passed { "passed" } else { "rejected" }
        );
        let binding = GateBinding {
            coglet: scope.coglet.clone(),
            repo: scope.repo.clone(),
            candidate: scope.candidate.clone(),
            base: scope.base.clone(),
            policy_revision: scope.policy_revision.clone(),
            wasm_sha256: scope.wasm_sha256.clone(),
        };
        authority.verify(authority.report(), &binding).unwrap();
        authority.verify(authority.report(), &binding).unwrap();
        let reports: Vec<_> = authority.reports().collect();
        assert_eq!(reports.len(), 2);
        for report in reports {
            authority.verify(report, &binding).unwrap();
        }
        let replay = authority
            .reports()
            .find(|r| r.kind == GateKind::JournalReplay)
            .unwrap();
        assert_eq!(
            replay.status, "passed",
            "actual independent replay, even when world assertion rejects"
        );
        let policy = coglet_hub::kernel::promotion::Policy::parse(&json!({
            "version":"0.1","status":"FROZEN","coglet":scope.coglet,"revision":scope.policy_revision,
            "control_role":"application","human_approval":false,
            "gates":[{"kind":"journal_replay","suite":"native-world-v1","max_age_ms":100},
                     {"kind":"headless_game","suite":"native-world-v1","max_age_ms":100}],
            "probation":{"window_ms":1000,"health_interval_ms":10,"health_timeout_ms":100,
                "max_consecutive_failures":2,"max_step_failures":3,"max_budget_violations":1}
        }), "application").unwrap();
        assert_eq!(
            policy
                .verify_reports(
                    &json!(authority.reports().collect::<Vec<_>>()),
                    &binding,
                    100,
                    &authority
                )
                .is_ok(),
            passed,
            "frozen policy requires BOTH native replay and world evidence without rearming the candidate"
        );
        let mut fake = authority.report().clone();
        fake.status = if passed { "rejected" } else { "passed" }.into();
        assert!(authority.verify(&fake, &binding).is_err());
        let again = || {
            candidate
                .optimizer_build("repo:game", scope.base.clone(), &scope.policy_revision)
                .unwrap()
        };
        assert!(
            operator
                .evaluate_world_pending_factory(&mut store, &peer, again(), make_suite())
                .is_err()
        );
        // Neither an alternate suite/assertion nor the older journal path may
        // obtain a second execution of this exact candidate/executable.
        assert!(
            operator
                .evaluate_world_pending_factory(
                    &mut store,
                    &peer,
                    again(),
                    suite(tools.clone(), world, 1)
                )
                .is_err()
        );
        let db = rusqlite::Connection::open(&database).unwrap();
        let raw: Vec<u8> = db.query_row("SELECT report FROM optimizer_native_evaluations_v1 WHERE report IS NOT NULL ORDER BY rowid DESC LIMIT 1", [], |r|r.get(0)).unwrap();
        let retained = coglet_proto::wire::decode(&raw).unwrap();
        let evidence = &retained["acquisition"];
        for field in ["request_sha256", "report_sha256", "archive_sha256"] {
            let digest = evidence[field].as_str().unwrap();
            let bytes = Store::open(&database)
                .unwrap()
                .build_evidence(digest)
                .unwrap()
                .unwrap();
            assert_eq!(hash(&bytes), digest);
        }
        assert_eq!(
            evidence["result"]["failure"],
            if passed {
                Value::Null
            } else {
                json!("minimum_actions")
            }
        );
        assert_eq!(evidence["result"]["code_tree"], scope.candidate);
        assert!(
            db.execute("DELETE FROM optimizer_native_evaluations_v1", [])
                .is_err()
        );
        assert!(
            db.execute("UPDATE optimizer_native_evaluations_v1 SET report=NULL", [])
                .is_err()
        );
        assert!(
            authority
                .qualify_installed(f.builder.compile(&f.request).unwrap())
                .is_err(),
            "world evidence alone is not receiver/state admission"
        );
        clock.store(1000, Ordering::SeqCst);
        assert!(authority.now_ms().is_err());
        clock.store(100, Ordering::SeqCst);
        // A backwards observation after expiry permanently poisons the shared
        // clock; it is not revived by a caller's earlier wall-clock value.
        assert!(authority.now_ms().is_err());
        // Each new independently pinned operator here represents a separate
        // world build, not reauthentication of the expired candidate.
    }
}
