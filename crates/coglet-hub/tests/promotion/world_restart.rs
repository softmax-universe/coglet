//! Authentic compiled-world installed application followed by actual host death.
//! This recovers exact receipts/evidence, NOT live Operator authority or probation.
//! No report import, clock reset, installed-basis transport or output enable.
use super::*;
use coglet_hub::kernel::promotion::{
    local_applied::{AppliedBinding, AppliedClient},
    local_health::{AttemptFence, HealthClient, OutputLeaseState},
};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "private helper for authentic native world restart proof"]
async fn embedded_world_child() {
    assert!(std::env::var_os(managed_restart::CHILD_ENV).is_some());
    exercise_mode(None, false, false, Some("gridbot")).await;
    panic!("world child must remain alive until its parent kills it");
}
fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}
pub(super) fn audit(db: &rusqlite::Connection) -> Vec<(i64, String)> {
    db.prepare("SELECT id,record FROM audit ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}
fn evaluation(db: &rusqlite::Connection) -> Vec<u8> {
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM optimizer_native_evaluations_v1",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    db.query_row(
        "SELECT report FROM optimizer_native_evaluations_v1 WHERE report IS NOT NULL",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "private child for the joined ticket/evidence/audit crash gate"]
async fn embedded_ticketed_world_child() {
    assert!(std::env::var_os(managed_restart::CHILD_ENV).is_some());
    exercise_mode(None, false, false, Some("gridbot-ticketed-activation")).await;
    panic!("ticketed world child must remain alive until killed");
}

/// The native run, injected proposal audit/receipt faults, rejected records,
/// receiver CAS and ticketed activation all belong to the SAME Store before
/// actual owner death. Recovery only observes custody; it cannot mint authority.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "compiled native guest, signed Factory binding, storage faults/CAS and SIGKILL recovery"]
async fn audit_and_receipts_survive_restart_atomically() {
    tokio::time::timeout(Duration::from_secs(180), proof_mode(true))
        .await
        .expect("bounded joined native audit/receipt restart gate");
}

#[path = "world_restart_custody.rs"]
mod custody;

pub(super) fn retained_custody(db: &rusqlite::Connection) -> Vec<(String, Vec<String>)> {
    custody::snapshot(db)
}

pub(super) async fn proof() {
    proof_mode(false).await;
}

async fn proof_mode(ticketed: bool) {
    let binary = std::env::var_os("COGLET_SANDBOX_DAEMON").expect("actual compiled native daemon");
    let rendezvous = tempfile::tempdir().unwrap();
    // Keep real child logs on assertion failure as well as success. This does
    // not export custody databases or reconstruct authority from the handoff.
    struct Logs(std::path::PathBuf, Option<std::path::PathBuf>);
    impl Drop for Logs {
        fn drop(&mut self) {
            if let Some(out) = &self.1 {
                let _ = std::fs::create_dir_all(out);
                for name in ["A.log", "B.log"] {
                    if self.0.join(name).is_file() {
                        let _ = std::fs::copy(self.0.join(name), out.join(name));
                    }
                }
            }
        }
    }
    let _logs = Logs(
        rendezvous.path().to_owned(),
        std::env::var_os("COGLET_M3_EVIDENCE_DIR").map(|out| {
            std::path::PathBuf::from(out).join(if ticketed {
                "ticketed-restart"
            } else {
                "restart"
            })
        }),
    );
    let ready = rendezvous.path().join("ready");
    let a_log = rendezvous.path().join("A.log");
    let log = std::fs::File::create(&a_log).unwrap();
    let mut a = Daemon(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                if ticketed {
                    "world_restart::embedded_ticketed_world_child"
                } else {
                    "world_restart::embedded_world_child"
                },
                "--nocapture",
            ])
            .env(managed_restart::CHILD_ENV, &ready)
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap(),
    );
    tokio::time::timeout(Duration::from_secs(120), async {
        while !ready.exists() {
            assert!(
                a.0.try_wait().unwrap().is_none(),
                "world child exited: {}",
                std::fs::read_to_string(&a_log).unwrap()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|e| {
        panic!(
            "world child readiness {e}: {}",
            std::fs::read_to_string(&a_log).unwrap()
        )
    });
    let root = std::path::PathBuf::from(std::fs::read_to_string(&ready).unwrap());
    // Kill/reap the actual owner of all receiver WAL handles. The ticketed
    // source has already retired; this proves post-retirement receiver custody,
    // not recovery of live Operator authority or an abandoned clock session.
    // No receiver destructor or graceful stop is used.
    a.0.kill().unwrap();
    assert!(!a.0.wait().unwrap().success());
    struct Custody(std::path::PathBuf);
    impl Drop for Custody {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _custody = Custody(root.clone());
    let saved = read_json(&root.join("handoff-applied.json"));
    let original = &saved["applied"];
    let operation = saved["operation"].as_str().unwrap();
    let ticket = saved["caller"]["ticket"]["ticket_id"]
        .as_str()
        .map(str::to_owned);
    assert_eq!(ticket.is_some(), ticketed);
    let mut config = read_json(&root.join("handoff-config.json"));
    let uid = unsafe { libc::geteuid() };
    let database = root.join("router/kernel.db");
    let before_db = rusqlite::Connection::open(&database).unwrap();
    let before_audit = audit(&before_db);
    let live_audit: Vec<(i64, String)> = serde_json::from_value(saved["audit"].clone()).unwrap();
    assert!(
        before_audit.starts_with(&live_audit),
        "live-owner audit bytes survive SIGKILL"
    );
    let before_evaluation = evaluation(&before_db);
    let retained_custody = custody::snapshot(&before_db);
    assert_eq!(
        serde_json::to_value(&retained_custody).unwrap(),
        saved["custody"],
        "original live-owner row digests survive actual owner death"
    );
    if ticketed {
        custody::ticket_binding(&before_db, &saved);
    }
    assert!(
        before_audit.iter().any(|(_, r)| {
            let r: Value = serde_json::from_str(r).unwrap();
            r["phase"] == "rejected"
        }),
        "original authentic admission refusals retained before restart"
    );
    let artifact = coglet_hub::Store::open(&database)
        .unwrap()
        .build_artifact(uid, operation)
        .unwrap()
        .unwrap();
    assert_eq!(hex::encode(&artifact.patch), saved["patch"]);
    let key = SecretKey::from_bytes(
        &std::fs::read(root.join("hub.key"))
            .unwrap()
            .try_into()
            .unwrap(),
    );
    let router = Endpoint::builder(presets::Minimal)
        .secret_key(key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let kernel = Kernel::open(root.join("router"), router.id(), Arc::new(|| Some(NOW))).unwrap();
    config["hub_addr"] = json!(router.addr().ip_addrs().next().unwrap());
    std::fs::write(
        root.join("handoff-config.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    let b_log = rendezvous.path().join("B.log");
    let mut b = Daemon(
        Command::new(binary)
            .arg("--router-service")
            .arg(root.join("handoff-config.json"))
            .env("TOKIO_WORKER_THREADS", "2")
            .stdout(std::process::Stdio::null())
            .stderr(std::fs::File::create(&b_log).unwrap())
            .spawn()
            .unwrap(),
    );
    let connection = tokio::time::timeout(Duration::from_secs(20), async {
        router.accept().await.unwrap().await.unwrap()
    })
    .await
    .unwrap_or_else(|e| {
        panic!(
            "native recovery connection {e}; status {:?}: {}",
            b.0.try_wait().unwrap(),
            std::fs::read_to_string(&b_log).unwrap()
        )
    });
    let session = coglet_proto::transport::Session::new(
        connection,
        router.id(),
        coglet_proto::transport::Role::Hub,
    )
    .unwrap();
    let incoming = session.clone();
    let server = tokio::spawn(async move {
        let _ = incoming.serve(Arc::new(kernel)).await;
    });
    let target = config["grants"]["coglet"].as_str().unwrap();
    let actor = format!("hub:{}", router.id());
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let status = session.request(json!({"method":"hub.status","target":target,
                "correlation_id":"d2".repeat(16),"timeout_ms":1000,"context":{"actor":actor},"params":{}})).await.unwrap();
            if status["type"]=="reply" {
                assert_eq!(status["result"]["state"], "running", "{status}; {}",std::fs::read_to_string(&b_log).unwrap());
                assert_eq!(status["result"]["live_tree"], original["commit"]);
                break;
            }
            assert_eq!(status["error"]["code"], "unauthenticated", "{status}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.expect("native enrollment/serving; no mutation retry");
    let client = AppliedClient::new(AppliedBinding {
        socket: root.join("producer"),
        producer_uid: uid,
        principal: "m3-consumer".into(),
        actor: actor.clone(),
        target: target.into(),
        // Original no-ticket local reader; the mutation ticket is verified in
        // retained code/context and used on the hub.receipt wire request below.
        ticket: None,
        generation: original["generation"].as_u64().unwrap(),
        commit: original["commit"].as_str().unwrap().into(),
        executable_sha256: original["executable_sha256"].as_str().unwrap().into(),
        router: router.id().to_string(),
    })
    .unwrap();
    let attested = client.attest().await.unwrap();
    assert_ne!(json!(attested.daemon_instance()), saved["daemon"]);
    assert_eq!(
        attested.result(),
        original,
        "cold native process preserves exact signed code, original scope, activation and receipt"
    );
    let sample = HealthClient::new(&attested).observe().await.unwrap();
    assert_eq!(sample.result().attempt_fence, AttemptFence::Clear);
    assert_eq!(sample.result().output_lease_state, OutputLeaseState::Closed);
    let mut receipt_request = json!({"method":"hub.receipt","target":target,
        "correlation_id":"d3".repeat(16),"timeout_ms":1000,"context":{"actor":actor},
        "params":{"operation_id":operation}});
    if let Some(ticket) = &ticket {
        receipt_request["context"]["ticket"] = json!(ticket);
    }
    let receipt = session.request(receipt_request).await.unwrap();
    assert_eq!(receipt["result"], original["receipt"]);
    let after = rusqlite::Connection::open(&database).unwrap();
    let after_audit = audit(&after);
    assert_eq!(
        custody::snapshot(&after),
        retained_custody,
        "all retained proposal/receipt/signing/evaluation/evidence bytes survive SIGKILL"
    );
    if ticketed {
        custody::ticket_binding(&after, &saved);
        let foreign = session
            .request(json!({"method":"hub.receipt","target":target,
            "correlation_id":"d4".repeat(16),"timeout_ms":1000,"context":{"actor":actor},
            "params":{"operation_id":operation}}))
            .await
            .unwrap();
        assert_eq!(foreign["error"]["code"], "not_found", "{foreign}");
        assert_eq!(custody::snapshot(&after), retained_custody);
    }
    assert!(
        after_audit.starts_with(&before_audit),
        "every original audit record survives byte-exact, including refusals"
    );
    assert_eq!(
        evaluation(&after),
        before_evaluation,
        "no evaluation retry or report reconstruction"
    );
    let retained = coglet_proto::wire::decode(&before_evaluation).unwrap();
    let evidence_store = coglet_hub::Store::open(&database).unwrap();
    for field in ["request_sha256", "report_sha256", "archive_sha256"] {
        let digest = retained["acquisition"][field].as_str().unwrap();
        let bytes = evidence_store.build_evidence(digest).unwrap().unwrap();
        assert_eq!(
            hash(&bytes),
            digest,
            "native evidence binding survives process death: {field}"
        );
    }
    assert_eq!(
        coglet_hub::Store::open(&database)
            .unwrap()
            .build_artifact(uid, operation)
            .unwrap()
            .unwrap(),
        artifact
    );
    assert_eq!(
        after
            .query_row(
                "SELECT count(*) FROM promotion_dispatch_signing_v1 WHERE operation_id=?1",
                [operation],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    assert_eq!(
        after
            .query_row(
                "SELECT count(*) FROM promotion_dispatch_attempts WHERE operation_id=?1",
                [operation],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    assert_eq!(after.query_row("SELECT count(*) FROM promotion_dispatch_receipts WHERE operation_id=?1 AND terminal=1",[operation],|r|r.get::<_,i64>(0)).unwrap(),1);
    if let Some(out) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        let out = std::path::PathBuf::from(out).join(if ticketed {
            "ticketed-restart"
        } else {
            "restart"
        });
        std::fs::create_dir_all(&out).unwrap();
        for (name, bytes) in [
            (
                "applied-receipt.json",
                serde_json::to_vec(&receipt).unwrap(),
            ),
            (
                "attested-applied.json",
                serde_json::to_vec(attested.result()).unwrap(),
            ),
            (
                "original-audit.json",
                serde_json::to_vec(&before_audit).unwrap(),
            ),
            ("original-evaluation.cbor", before_evaluation),
            (
                "retained-custody.json",
                serde_json::to_vec(&retained_custody).unwrap(),
            ),
            (
                "original-caller.json",
                serde_json::to_vec(&saved["caller"]).unwrap(),
            ),
        ] {
            std::fs::write(out.join(name), bytes).unwrap();
        }
        std::fs::copy(&a_log, out.join("A.log")).unwrap();
        std::fs::copy(&b_log, out.join("B.log")).unwrap();
    }
    eprintln!(
        "authentic world application survived SIGKILL; stock native receipt {receipt}; outputs closed; authority recovery NOT claimed"
    );
    server.abort();
    let _ = server.await;
    router.close().await;
}
