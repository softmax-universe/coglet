//! Fault injection only: genuine build and world tools, isolated Store per fault.
//! No substituted successful acquisition or production acceptance is claimed.
use super::*;
use coglet_hub::build::Candidate;
use std::os::unix::fs::PermissionsExt;

pub fn controls(candidate: &Candidate, tools: WorldDeployment) {
    for mode in [
        "helper_failure",
        "deployment_drift",
        "evidence",
        "report",
        "audit",
        "late_clock",
        "regressed_clock",
    ] {
        let root = tempfile::tempdir().unwrap();
        let database = root.path().join("kernel.db");
        let mut store = Store::open(&database).unwrap();
        let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
        let build = || {
            candidate
                .optimizer_build("repo:game", Some("11".repeat(32)), &"aa".repeat(16))
                .unwrap()
        };
        let q = build();
        let mut run_tools = tools.clone();
        let called = root.path().join("helper-called");
        if matches!(mode, "helper_failure" | "deployment_drift") {
            // Explicit refusal-only host fault. This interpreter can never yield
            // authority and is never counted as native behavioral qualification.
            let environment = root.path().join("environment");
            fs::create_dir_all(environment.join("bin")).unwrap();
            fs::create_dir(environment.join("__pycache__")).unwrap();
            fs::set_permissions(
                environment.join("__pycache__"),
                fs::Permissions::from_mode(0o700),
            )
            .unwrap();
            let python = environment.join("bin/python");
            fs::write(
                &python,
                format!(
                    "#!/bin/sh\nprintf called > '{}'\nexit 7\n",
                    called.display()
                ),
            )
            .unwrap();
            fs::set_permissions(&python, fs::Permissions::from_mode(0o500)).unwrap();
            fs::set_permissions(&environment, fs::Permissions::from_mode(0o700)).unwrap();
            fs::set_permissions(environment.join("bin"), fs::Permissions::from_mode(0o700))
                .unwrap();
            run_tools.environment = environment;
            run_tools.python = python;
            run_tools.sha256 = run_tools.identity().unwrap();
        }
        let evaluation = suite(run_tools.clone(), "gridbot", 1);
        let mut pin = OperatorPin {
            uid: unsafe { libc::geteuid() },
            actor: format!("hub:{}", iroh::SecretKey::from_bytes(&[8; 32]).public()),
            state_preservation: Some(coglet_hub::build::operator::PrivateStateReview {
                scope: q.scope().clone(),
                evidence_ref: "fixture:asserted-state-review-not-production-proof".into(),
                decision: coglet_hub::build::operator::PrivateStateDecision::PreserveSurvivingStateWithoutUndo,
            }),
            scope: q.scope().clone(),
            replay: evaluation.pin().unwrap(),
            ticket: None,
            epoch: 1,
            expires_at_ms: 1000,
        };
        let factory = ed25519_dalek::SigningKey::from_bytes(&[67; 32]).verifying_key();
        let calls = Arc::new(AtomicU64::new(0));
        let operator = Operator::new(pin.clone(), factory, epoch.clone(), {
            let calls = calls.clone();
            Arc::new(move || {
                let call = calls.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(if call >= 5 && mode == "late_clock" {
                    1000
                } else if call >= 5 && mode == "regressed_clock" {
                    99
                } else {
                    100
                })
            })
        })
        .unwrap();
        let db = rusqlite::Connection::open(&database).unwrap();
        match mode {
            "evidence" => db.execute_batch("CREATE TRIGGER fail_finish BEFORE INSERT ON build_evidence BEGIN SELECT RAISE(ABORT,'injected evidence'); END;").unwrap(),
            "report" => db.execute_batch("CREATE TABLE IF NOT EXISTS optimizer_native_evaluations_v1(id TEXT PRIMARY KEY NOT NULL,report BLOB); CREATE TRIGGER fail_finish BEFORE UPDATE ON optimizer_native_evaluations_v1 BEGIN SELECT RAISE(ABORT,'injected report'); END;").unwrap(),
            "audit" => db.execute_batch("CREATE TRIGGER fail_finish BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='local.optimizer.evaluate.complete' BEGIN SELECT RAISE(ABORT,'injected audit'); END;").unwrap(),
            "deployment_drift" => fs::write(run_tools.environment.join("__pycache__/untrusted.pyc"), b"drift").unwrap(),
            _ => (),
        }
        let (peer, _other) = tokio::net::UnixStream::pair().unwrap();
        assert!(
            operator
                .evaluate_world(&mut store, &peer, q, evaluation, None)
                .is_err(),
            "{mode}"
        );
        if mode == "helper_failure" {
            assert!(called.exists());
        }
        if mode == "deployment_drift" {
            assert!(!called.exists());
        }
        let reopened = rusqlite::Connection::open(&database).unwrap();
        let counts: (i64, i64) = reopened
            .query_row(
                "SELECT count(*),count(report) FROM optimizer_native_evaluations_v1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(counts, (1, 0), "burn remains pending/terminal: {mode}");
        let count: i64 = reopened
            .query_row("SELECT count(*) FROM build_evidence", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0, "no orphan evidence: {mode}");
        let audits: (i64,i64) = reopened.query_row("SELECT sum(json_extract(record,'$.method')='local.optimizer.evaluate.begin'),sum(json_extract(record,'$.method')='local.optimizer.evaluate.complete') FROM audit",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
        assert_eq!(
            audits,
            (1, 0),
            "finish report/blobs/audit roll back together: {mode}"
        );
        if matches!(mode, "late_clock" | "regressed_clock") {
            assert!(calls.load(Ordering::SeqCst) >= 5);
        }
        // A newly authenticated service, changed tool/assertion pins and repaired
        // fault still cannot execute the same burned candidate after Store reopen.
        reopened
            .execute_batch("DROP TRIGGER IF EXISTS fail_finish")
            .unwrap();
        let live = suite(tools.clone(), "gridbot", 1);
        pin.replay = live.pin().unwrap();
        let repaired = Operator::new(pin, factory, epoch, Arc::new(|| Ok(100))).unwrap();
        let mut reopened_store = Store::open(&database).unwrap();
        assert!(
            repaired
                .evaluate_world(&mut reopened_store, &peer, build(), live, None)
                .is_err(),
            "no rearm after {mode}"
        );
    }
}
