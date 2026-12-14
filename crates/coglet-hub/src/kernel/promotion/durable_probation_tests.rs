//! Component tests with real Store writers and UID-authenticated Unix clients.
//! The scripted producer frames and terminal dispatch fixtures are not native
//! cogletd or production artifact/activation qualification.
use super::super::local_applied::{AppliedBinding, tests::current};
use super::super::local_emergency::EmergencyBinding;
use super::super::{
    BoundaryIntent, GateBinding, PromotionBoundary, local_health::tests::archived_good,
};
use super::*;
use coglet_proto::manage_patch::{Patch, code_tree_hash};
use iroh::SecretKey;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
};

use crate::kernel::tests::promotion_contention::fixture;
use fixture::{FixtureAuthority, caller, fixture_files, fixture_wasm_hash, policy, propose};

const BOOT: &str = "component-boot";
const INITIAL_MS: u64 = 100;

#[path = "restore_tests.rs"]
mod restore_tests;

struct Signer(BTreeMap<String, String>);
impl PromotionBoundary for Signer {
    fn prepare(&self, binding: &GateBinding, generation: u64) -> Result<BoundaryIntent> {
        let base = binding.base.as_ref().ok_or(Error::Invalid)?;
        let patch = signed(
            &binding.coglet,
            json!({
                "revision": binding.candidate, "generation": generation, "base": base,
                "files": if self.0.contains_key("legacy.txt") {
                    json!([{"path":"legacy.txt"}])
                } else {
                    json!([{"path":"bin/step.wasm","bytes":fixture_files()["bin/step.wasm"]}])
                },
            }),
        );
        let patch = wire::encode(&patch).unwrap();
        Ok(BoundaryIntent {
            sha256: hex::encode(Sha256::digest(&patch)),
            patch,
            base_files: self.0.clone(),
        })
    }
}

fn signed(target: &str, mut value: Value) -> Value {
    let key = SecretKey::from_bytes(&[42; 32]);
    value["signature"] = json!("0".repeat(128));
    let patch = Patch::from_value(value.clone()).unwrap();
    let signature = key.sign(&patch.preimage(&key.public().to_string(), target).unwrap());
    value["signature"] = json!(hex::encode(signature.to_bytes()));
    value
}

struct Rig {
    root: tempfile::TempDir,
    kernel: Kernel,
    hub: EndpointId,
    device: EndpointId,
    ordinary: Arc<UnixListener>,
    reserved: Arc<UnixListener>,
    supervisor: ProbationSupervisor,
    binding: AppliedBinding,
    applied: Value,
    reply: Value,
    request: Value,
    now: Arc<AtomicU64>,
}

impl Rig {
    async fn new(terminal: bool) -> Self {
        Self::new_at(terminal, 1).await
    }

    async fn new_at(terminal: bool, prior: u64) -> Self {
        let root = tempfile::Builder::new().prefix("dp-").tempdir().unwrap();
        let (kernel, hub, target) = fixture::setup_with_methods(
            root.path(),
            &SecretKey::generate(),
            &["manage.patch", "hub.receipt"],
        )
        .await;
        let mut db = Connection::open(root.path().join("kernel.db")).unwrap();
        let device: String = db
            .query_row("SELECT device FROM proto_delegations", [], |r| r.get(0))
            .unwrap();
        let device = device.parse().unwrap();

        // Component baseline stands in for the future live/restore integration.
        let mut base_files = fixture_files();
        base_files.insert("legacy.txt".into(), "01".into());
        let base = code_tree_hash(&base_files).unwrap();
        db.execute(
            "INSERT INTO promotion_state VALUES (?1,?2,?3,NULL,'stable')",
            params![target, prior.to_string(), base],
        )
        .unwrap();

        let mut prop = propose(&target, "1");
        prop["expected_generation"] = json!(prior);
        prop["base"] = json!(base);
        prop["gates"][0]["base"] = json!(base);
        let proposed = fixture::request(&kernel, caller(), &prop).await;
        let input = json!({"version":"0.1","correlation_id":"2".repeat(32),"op":"promote",
            "coglet":target,"proposal_id":proposed["result"]["proposal_id"],"expected_generation":prior});
        let response = kernel
            .promotion_request(
                caller(),
                wire::encode(&input).unwrap(),
                Arc::new(FixtureAuthority),
            )
            .await
            .unwrap();
        assert_eq!(
            wire::decode(&response).unwrap()["result"]["state"],
            "activating"
        );
        let operation: String = db
            .query_row(
                "SELECT operation_id FROM promotion_unsigned_intents_v1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let (bundle, request, reply) = scripted_dispatch(
            &mut db,
            hub,
            device,
            &target,
            &operation,
            terminal,
            Signer(base_files.clone()),
        );

        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket = root.path().join("p");
        let ordinary = listen(&socket);
        let reserved = listen(&root.path().join("p.revoke"));
        let (mut binding, mut applied) = current(true);
        binding.socket = socket;
        binding.actor = caller().actor;
        binding.target = target;
        binding.ticket = None;
        binding.router = hub.to_string();
        binding.generation = prior + 1;
        binding.commit = fixture::fixture_revision();
        binding.executable_sha256 = fixture_wasm_hash();
        let a = &mut applied["result"];
        a["target"] = json!(binding.target);
        a["router"] = json!(binding.router);
        a["initial"]["router"] = json!(binding.router);
        a["generation"] = json!(binding.generation);
        a["commit"] = json!(binding.commit);
        a["executable_sha256"] = json!(binding.executable_sha256);
        a["code"]["patch"] = wire::decode(&bundle).unwrap();
        a["code"]["scope"] = json!({"actor":binding.actor,"method":"manage.patch"});
        a["code"]["operation_id"] = json!(operation);
        a["code"]["intent"] = json!(PatchOperation::new(hub, &request).unwrap().intent());
        a["initial"]["code"]["patch"] = signed(
            &binding.target,
            json!({"revision":base,"generation":prior,"files":base_files.iter()
                .map(|(path, bytes)| json!({"path":path,"bytes":bytes})).collect::<Vec<_>>()}),
        );
        a["boundary"]["operation_id"] = json!(operation);
        a["receipt"] = reply["result"].clone();
        let supervisor = ProbationSupervisor::new(
            &operation,
            device,
            AppliedClient::new(binding.clone()).unwrap(),
            emergency(&binding).unwrap(),
        )
        .unwrap();
        Self {
            root,
            kernel,
            hub,
            device,
            ordinary,
            reserved,
            supervisor,
            binding,
            applied,
            reply,
            request,
            now: Arc::new(AtomicU64::new(INITIAL_MS)),
        }
    }

    fn open(&self) -> Kernel {
        Kernel::open(self.root.path(), self.hub, Arc::new(|| Some(1))).unwrap()
    }

    fn db(&self) -> Connection {
        Connection::open(self.root.path().join("kernel.db")).unwrap()
    }

    fn clock(&self) -> Clock {
        let now = self.now.clone();
        Arc::new(move || Ok((BOOT.into(), now.load(Ordering::SeqCst))))
    }

    async fn begin(&self) -> Result<SupervisionDecision> {
        self.kernel
            .supervise_probation(
                &self.supervisor,
                Mode::Begin(Arc::new(FixtureAuthority)),
                self.clock(),
            )
            .await
    }

    async fn check(&self, kernel: &Kernel) -> Result<SupervisionDecision> {
        kernel
            .supervise_probation(&self.supervisor, Mode::Observe, self.clock())
            .await
    }

    fn health(&self, sequence: u64, millis: u64, committed: u64) -> Value {
        let mut health = archived_good().remove(0);
        health["daemon_instance"] = self.applied["daemon_instance"].clone();
        let h = &mut health["result"];
        let a = &self.applied["result"];
        for k in ["target", "generation", "commit", "executable_sha256"] {
            h[k] = a[k].clone();
        }
        h["activation"] = a["boundary"].clone();
        h["applied_operation_id"] = a["code"]["operation_id"].clone();
        h["observation_sequence"] = json!(sequence);
        h["counters"] =
            json!({"attempted":committed,"committed":committed,"failed":0,"budget_exceeded":0});
        h["clock"] = json!({"supervisor_boot":BOOT, "runtime_anchor":"f".repeat(64),
            "continuous_millis":millis,"logical_millis":millis,"runtime_boundary_millis":0,
            "anchor_continuous_millis":0,"anchor_logical_millis":0});
        h["lifecycle"] = json!("running");
        h["attempt_fence"] = json!("clear");
        h["code_pending"] = json!(false);
        h["output_lease_state"] = json!("enabled");
        health
    }

    fn ordinary(&self, health: Value) -> tokio::task::JoinHandle<()> {
        let (ordinary, applied) = (self.ordinary.clone(), self.applied.clone());
        tokio::spawn(async move {
            let (stream, request) = read(&ordinary).await;
            assert_eq!(request["method"], "attest_applied");
            send(stream, &request, applied).await;
            let (stream, request) = read(&ordinary).await;
            assert_eq!(request["method"], "observe_health");
            send(stream, &request, health).await;
        })
    }

    fn revoke_reply(&self) -> Value {
        json!({"version":1,"ok":true,"method":"revoke_output_lease",
            "daemon_instance":self.applied["daemon_instance"],
            "result":{"lease":"revoked","gate":"closed","in_flight_drained":true,
            "durable":"recorded","daemon_instance":self.applied["daemon_instance"]}})
    }

    fn reserved(&self, outcome: Value, assert_no_terminal: bool) -> tokio::task::JoinHandle<()> {
        let (reserved, db) = (self.reserved.clone(), self.root.path().join("kernel.db"));
        tokio::spawn(async move {
            let (stream, request) = read(&reserved).await;
            assert_eq!(request["method"], "revoke_output_lease");
            if assert_no_terminal {
                assert_eq!(terminal_count(&Connection::open(db).unwrap()), 0);
            }
            send(stream, &request, outcome).await;
        })
    }
}

// Scripted receiver evidence for testing Store and authenticated local-client
// integration. The fixture does not execute the admitted patch.
fn scripted_dispatch(
    db: &mut Connection,
    hub: EndpointId,
    device: EndpointId,
    target: &str,
    operation: &str,
    terminal: bool,
    signer: Signer,
) -> (Vec<u8>, Value, Value) {
    let eligibility = dispatch_check::Eligibility {
        target,
        operation,
        device,
        authority: &FixtureAuthority,
        hub,
        clock: &|| Some(1),
    };
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    custody::ensure_fresh(&tx, operation).unwrap();
    let input = eligibility.signing_input(&tx).unwrap();
    custody::claim_signing(&tx, target, operation, input.generation).unwrap();
    tx.commit().unwrap();
    let signed = signer.prepare(&input.binding, input.generation).unwrap();
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let checked = eligibility.retain(&tx, &input, signed).unwrap();
    let request = patch_request(target, operation, &checked);
    custody::claim(&tx, &request, &checked.sha256).unwrap();
    let reply = json!({
        "type":"reply","correlation_id":operation,
        "result":{"state":"applied","operation_id":operation,"step":4,"error":null},
    });
    if terminal {
        custody::record(&tx, &request, &reply).unwrap();
    }
    tx.commit().unwrap();
    (checked.bundle, request, reply)
}

#[tokio::test]
async fn reopened_applied_before_begin_is_contained_without_forward_authority() {
    let rig = Rig::new(true).await;
    let reopened = rig.open();
    let revoke = rig.reserved(rig.revoke_reply(), true);
    assert!(matches!(
        rig.check(&reopened).await.unwrap(),
        SupervisionDecision::RollbackRequired(_)
    ));
    revoke.await.unwrap();
    let db = rig.db();
    assert_eq!(terminal_count(&db), 1);
    assert_eq!(pending(&db), None);
    let phase: String = db
        .query_row("SELECT state FROM promotion_state", [], |r| r.get(0))
        .unwrap();
    assert_eq!(phase, "rollback_required");
    let pins: i64 = db
        .query_row("SELECT count(*) FROM promotion_probation_pins", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(pins, 0); // No fresh success or policy pins were fabricated.
    assert!(matches!(rig.check(&reopened).await, Err(Error::Denied)));
}

#[tokio::test]
async fn interrupted_begin_without_terminal_dispatch_cannot_create_probation() {
    let rig = Rig::new(false).await;
    assert!(matches!(rig.check(&rig.open()).await, Err(Error::Denied)));
    let checks: i64 = rig
        .db()
        .query_row("SELECT count(*) FROM promotion_probation_checks", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(checks, 0);
}

fn terminal_count(db: &Connection) -> i64 {
    db.query_row(
        "SELECT count(*) FROM promotion_probation_history WHERE decision='rollback_required'",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

fn pending(db: &Connection) -> Option<String> {
    db.query_row("SELECT pending FROM promotion_probation_checks", [], |r| {
        r.get(0)
    })
    .unwrap()
}

fn emergency(
    b: &AppliedBinding,
) -> std::result::Result<EmergencyClient, super::super::local_emergency::EmergencyError> {
    EmergencyClient::new(EmergencyBinding {
        socket: b.socket.clone(),
        producer_uid: b.producer_uid,
        principal: b.principal.clone(),
        actor: b.actor.clone(),
        target: b.target.clone(),
        ticket: b.ticket.clone(),
        stop_operation_id: "9".repeat(32),
    })
}

fn listen(path: &Path) -> Arc<UnixListener> {
    let listener = UnixListener::bind(path).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    Arc::new(listener)
}

async fn read(listener: &UnixListener) -> (UnixStream, Value) {
    let (stream, _) = tokio::time::timeout(Duration::from_secs(8), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut reader = BufReader::new(stream);
    let mut bytes = Vec::new();
    reader.read_until(b'\n', &mut bytes).await.unwrap();
    let request = serde_json::from_slice(&bytes).unwrap();
    (reader.into_inner(), request)
}

async fn send(mut stream: UnixStream, request: &Value, mut reply: Value) {
    reply["nonce"] = request["nonce"].clone();
    if reply["ok"] == true {
        for k in ["principal", "actor", "target", "ticket"] {
            reply[k] = request[k].clone();
        }
    }
    let mut line = serde_json::to_vec(&reply).unwrap();
    line.push(b'\n');
    stream.write_all(&line).await.unwrap();
}

#[tokio::test]
async fn begin_requires_terminal_dispatch_matching_clients_and_exact_applied_operation() {
    let rig = Rig::new(false).await;
    let mut wrong = rig.binding.clone();
    wrong.producer_uid = wrong.producer_uid.wrapping_add(1);
    assert!(
        ProbationSupervisor::new(
            &rig.supervisor.operation,
            rig.device,
            AppliedClient::new(wrong).unwrap(),
            emergency(&rig.binding).unwrap(),
        )
        .is_err()
    );
    assert!(rig.begin().await.is_err());
    assert_eq!(
        rig.db()
            .query_row("SELECT count(*) FROM promotion_probation_checks", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let mut db = rig.db();
    let tx = db.transaction().unwrap();
    custody::record(&tx, &rig.request, &rig.reply).unwrap();
    tx.commit().unwrap();

    let original = lifecycle_row(&db);
    let mut wrong = rig.applied.clone();
    for key in ["code", "receipt", "boundary"] {
        wrong["result"][key]["operation_id"] = json!("a".repeat(32));
    }
    let ordinary = rig.ordinary.clone();
    let task = tokio::spawn(async move {
        let (s, r) = read(&ordinary).await;
        send(s, &r, wrong).await;
    });
    let reserved = rig.reserved(rig.revoke_reply(), true);
    assert!(matches!(
        rig.begin().await.unwrap(),
        SupervisionDecision::RollbackRequired(_)
    ));
    task.await.unwrap();
    reserved.await.unwrap();
    assert_eq!(terminal_count(&db), 1);
    let failed = lifecycle_row(&db);
    assert_eq!(failed.live, original.live);
    assert_eq!(failed.pending, original.pending);
    assert_eq!(failed.state, "rollback_required");
    assert_eq!(
        proposal_phase(&db, failed.pending.as_deref().unwrap()),
        "rollback_required"
    );
    assert_no_lkg(&db);
}

#[tokio::test]
async fn reopen_refuses_duplicate_and_regressed_counter_near_uint64() {
    for (sequence, committed) in [(u64::MAX - 1, u64::MAX - 1), (u64::MAX, u64::MAX - 2)] {
        let rig = Rig::new(true).await;
        let first = rig.ordinary(rig.health(u64::MAX - 1, INITIAL_MS, u64::MAX - 1));
        assert!(matches!(
            rig.begin().await.unwrap(),
            SupervisionDecision::Observing
        ));
        first.await.unwrap();

        let db = rig.db();
        let snapshot: Vec<u8> = db
            .query_row(
                "SELECT snapshot FROM promotion_probation_history",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let saved: Value = serde_json::from_slice(&snapshot).unwrap();
        assert_eq!(saved["water"]["attempted"], (u64::MAX - 1).to_string());
        rig.now.store(INITIAL_MS + 1, Ordering::SeqCst);
        let reopened = rig.open();
        let ordinary = rig.ordinary(rig.health(sequence, INITIAL_MS + 1, committed));
        let reserved = rig.reserved(rig.revoke_reply(), true);
        assert!(matches!(
            rig.check(&reopened).await.unwrap(),
            SupervisionDecision::RollbackRequired(_)
        ));
        ordinary.await.unwrap();
        reserved.await.unwrap();
        assert_eq!(terminal_count(&db), 1);
        assert_eq!(pending(&db), None);
    }
}

#[tokio::test]
async fn pinned_policy_controls_stability_at_expiry_and_timeout_wins_at_equality() {
    for timed_out in [false, true] {
        let rig = Rig::new(true).await;
        let db = rig.db();
        let first = rig.ordinary(rig.health(1, INITIAL_MS, 0));
        assert!(matches!(
            rig.begin().await.unwrap(),
            SupervisionDecision::Observing
        ));
        first.await.unwrap();

        // Bypass the public replacement guard to exercise the pinned reducer
        // against an independent writer changing the current policy pointer.
        let mut replacement = policy(&rig.binding.target, "b");
        replacement["probation"]["window_ms"] = json!(10);
        replacement["probation"]["health_timeout_ms"] = json!(10);
        db.execute(
            "INSERT INTO policy_revisions VALUES (?1,?2,?3,?4)",
            params![
                rig.binding.target,
                "b".repeat(32),
                wire::encode(&replacement).unwrap(),
                "a".repeat(32)
            ],
        )
        .unwrap();
        db.execute("UPDATE policy_current SET revision=?1", ["b".repeat(32)])
            .unwrap();
        let reopened = rig.open();
        for i in 1..=11 {
            let now = INITIAL_MS + i * 90;
            rig.now.store(now, Ordering::SeqCst);
            let ordinary = rig.ordinary(rig.health(i + 1, now, i));
            assert!(matches!(
                rig.check(&reopened).await.unwrap(),
                SupervisionDecision::Observing
            ));
            ordinary.await.unwrap();
        }
        let now = if timed_out {
            INITIAL_MS + 1090
        } else {
            INITIAL_MS + 1000
        };
        rig.now.store(now, Ordering::SeqCst);
        let ordinary = rig.ordinary(rig.health(13, now, 12));
        let reserved = timed_out.then(|| rig.reserved(rig.revoke_reply(), true));
        let got = rig.check(&reopened).await.unwrap();
        ordinary.await.unwrap();
        if let Some(reserved) = reserved {
            assert!(matches!(got, SupervisionDecision::RollbackRequired(_)));
            reserved.await.unwrap();
        } else {
            assert!(matches!(got, SupervisionDecision::Stable));
        }
        let state: String = db
            .query_row("SELECT state FROM promotion_state", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            state,
            if timed_out {
                "rollback_required"
            } else {
                "stable"
            }
        );
    }
}

#[tokio::test]
async fn pending_is_committed_before_reads_and_concurrent_reopen_cannot_clear_it() {
    let rig = Rig::new(true).await;
    let db = rig.db();
    let begin = rig.begin();
    tokio::pin!(begin);
    let (stream, request) = tokio::select! {
        first = &mut begin => panic!("decision before socket barrier: {first:?}"),
        accepted = read(&rig.ordinary) => accepted,
    };
    assert_eq!(request["method"], "attest_applied");
    let token = pending(&db).expect("another SQLite connection sees committed guard");
    let reopened = rig.open();

    let reserved = rig.reserved(rig.revoke_reply(), true);
    assert!(rig.check(&reopened).await.is_err());
    reserved.await.unwrap();
    assert_eq!(pending(&db), Some(token.clone()));
    assert_eq!(terminal_count(&db), 1);
    assert_eq!(lifecycle_row(&db).state, "rollback_required");
    assert_ne!(
        lifecycle_row(&db).live.as_deref(),
        Some(rig.binding.commit.as_str())
    );
    assert_no_lkg(&db);

    let second_revoke = rig.reserved(rig.revoke_reply(), false);
    send(stream, &request, rig.applied.clone()).await;
    assert!(begin.await.is_err());
    second_revoke.await.unwrap();
    assert_eq!(pending(&db), Some(token));
    assert_eq!(terminal_count(&db), 1);
}

#[tokio::test]
async fn audit_failure_and_revoke_refusal_preserve_unresolved_guard_across_reopen() {
    for refuse in [false, true] {
        let rig = Rig::new(true).await;
        let db = rig.db();
        let ordinary = rig.ordinary(rig.health(1, INITIAL_MS, 0));
        assert!(matches!(
            rig.begin().await.unwrap(),
            SupervisionDecision::Observing
        ));
        ordinary.await.unwrap();
        let before = rig.kernel.audit().await.unwrap();
        let now = INITIAL_MS + if refuse { 100 } else { 1 };
        rig.now.store(now, Ordering::SeqCst);
        if !refuse {
            db.execute_batch(
                "CREATE TRIGGER fail_probation_audit BEFORE INSERT ON audit
                BEGIN SELECT RAISE(ABORT,'component fault'); END;",
            )
            .unwrap();
        }
        let ordinary = rig.ordinary(rig.health(2, now, 1));
        let outcome = if refuse {
            json!({"version":1,"ok":false,"error":{"code":"permission_denied","retryable":false}})
        } else {
            rig.revoke_reply()
        };
        let reserved = rig.reserved(outcome, true);
        assert!(rig.check(&rig.kernel).await.is_err());
        ordinary.await.unwrap();
        reserved.await.unwrap();

        let token = pending(&db).expect("failure kept guard");
        assert_eq!(terminal_count(&db), 0);
        assert_eq!(rig.kernel.audit().await.unwrap(), before);
        db.execute_batch("DROP TRIGGER IF EXISTS fail_probation_audit")
            .unwrap();
        let reopened = rig.open();
        let reserved = rig.reserved(rig.revoke_reply(), true);
        assert!(rig.check(&reopened).await.is_err());
        reserved.await.unwrap();
        assert_eq!(pending(&db), Some(token));
        let mut ack: Value = db
            .query_row(
                "SELECT revoke FROM promotion_probation_history WHERE decision='rollback_required'",
                [],
                |r| Ok(serde_json::from_slice(&r.get::<_, Vec<u8>>(0)?).unwrap()),
            )
            .unwrap();
        assert_eq!(ack["nonce"].as_str().unwrap().len(), 32);
        for k in ["nonce", "principal", "actor", "target", "ticket"] {
            ack.as_object_mut().unwrap().remove(k);
        }
        assert_eq!(ack, rig.revoke_reply());
    }
}

#[tokio::test]
async fn retained_identity_and_history_refuse_replace_update_and_delete() {
    let rig = Rig::new(true).await;
    let ordinary = rig.ordinary(rig.health(1, INITIAL_MS, 0));
    assert!(matches!(
        rig.begin().await.unwrap(),
        SupervisionDecision::Observing
    ));
    ordinary.await.unwrap();
    let db = rig.db();
    db.execute_batch("PRAGMA recursive_triggers=OFF").unwrap();
    for table in ["checks", "pins", "history"] {
        let table = format!("promotion_probation_{table}");
        for sql in [
            format!("INSERT OR REPLACE INTO {table} SELECT * FROM {table}"),
            format!(
                "UPDATE OR REPLACE {table} SET operation='{}'",
                "f".repeat(32)
            ),
            format!("DELETE FROM {table}"),
        ] {
            assert!(db.execute(&sql, []).is_err(), "{sql}");
        }
    }
    assert!(db.execute("INSERT OR REPLACE INTO promotion_probation_history
        SELECT sequence,operation,?1,decision,snapshot,health,revoke FROM promotion_probation_history",
        ["f".repeat(32)],
    ).is_err());
    assert!(db.execute("INSERT OR REPLACE INTO promotion_probation_history
        SELECT sequence+1,operation,token,decision,snapshot,health,revoke FROM promotion_probation_history",
        [],
    ).is_err());
}

#[tokio::test]
async fn final_writer_clock_unavailable_or_wrong_boot_requires_reserved_fence() {
    for wrong_boot in [false, true] {
        let rig = Rig::new(true).await;
        let ordinary = rig.ordinary(rig.health(1, INITIAL_MS, 0));
        assert!(matches!(
            rig.begin().await.unwrap(),
            SupervisionDecision::Observing
        ));
        ordinary.await.unwrap();

        let db_path = rig.root.path().join("kernel.db");
        let clock: Clock = Arc::new(move || {
            let mut other = Connection::open(&db_path).unwrap();
            assert!(pending(&other).is_some());
            crate::sqlite::busy_timeout(&other, Duration::ZERO).unwrap();
            assert!(matches!(
                other.transaction_with_behavior(TransactionBehavior::Immediate),
                Err(rusqlite::Error::SqliteFailure(e, _))
                    if e.code == rusqlite::ErrorCode::DatabaseBusy
            ));
            if wrong_boot {
                Ok(("new-boot".into(), INITIAL_MS + 1))
            } else {
                Err(Error::Unavailable)
            }
        });
        let ordinary = rig.ordinary(rig.health(2, INITIAL_MS + 1, 0));
        let reserved = rig.reserved(rig.revoke_reply(), true);
        let got = rig
            .kernel
            .supervise_probation(&rig.supervisor, Mode::Observe, clock)
            .await
            .unwrap();
        assert!(matches!(got, SupervisionDecision::RollbackRequired(_)));
        ordinary.await.unwrap();
        reserved.await.unwrap();
        assert_eq!(terminal_count(&rig.db()), 1);
    }
}

fn interrupted_claim(rig: &Rig) -> String {
    match claim(&mut rig.db(), &rig.supervisor, rig.hub, true).unwrap() {
        Claim::Owned(token) => token,
        Claim::Unresolved(_) | Claim::InterruptedBegin(_) => {
            panic!("fixture must acquire a fresh begin claim")
        }
    }
}

async fn check_without_sampling(rig: &Rig) -> Result<SupervisionDecision> {
    rig.kernel
        .supervise_probation(
            &rig.supervisor,
            Mode::Observe,
            Arc::new(|| panic!("a failed claim must not sample the clock")),
        )
        .await
}

async fn reserved_after_claim_failure(
    rig: &Rig,
    check: impl Future<Output = Result<SupervisionDecision>>,
    outcome: Value,
    after_request: impl FnOnce(),
) -> Result<SupervisionDecision> {
    tokio::pin!(check);
    let (stream, request) = tokio::select! {
        result = &mut check => panic!("claim returned before reserved revoke: {result:?}"),
        _ = read(&rig.ordinary) => panic!("a failed claim contacted the ordinary socket"),
        accepted = read(&rig.reserved) => accepted,
    };
    assert_eq!(request["method"], "revoke_output_lease");
    after_request();
    send(stream, &request, outcome).await;
    check.await
}

#[tokio::test]
async fn failed_poison_update_revokes_and_preserves_pending_claim() {
    let rig = Rig::new(true).await;
    let token = interrupted_claim(&rig);
    let db = rig.db();
    db.execute_batch(
        "CREATE TRIGGER fail_probation_poison BEFORE UPDATE OF poisoned ON promotion_probation_checks
         BEGIN SELECT RAISE(ABORT,'poison update fault'); END;",
    )
    .unwrap();

    let got = reserved_after_claim_failure(
        &rig,
        check_without_sampling(&rig),
        rig.revoke_reply(),
        || {},
    )
    .await;
    assert!(matches!(
        got,
        Err(Error::Storage(rusqlite::Error::SqliteFailure(_, Some(message))))
            if message == "poison update fault"
    ));
    assert_eq!(pending(&db), Some(token));
    assert_eq!(terminal_count(&db), 0);
}

#[tokio::test]
async fn busy_claim_writer_revokes_before_independent_writer_releases() {
    let rig = Rig::new(true).await;
    let token = interrupted_claim(&rig);
    rig.kernel
        .work(|s| {
            crate::sqlite::busy_timeout(&s.store.db, Duration::ZERO)?;
            Ok(())
        })
        .await
        .unwrap();
    let mut db = rig.db();
    let writer = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();

    let got = reserved_after_claim_failure(
        &rig,
        check_without_sampling(&rig),
        rig.revoke_reply(),
        || drop(writer),
    )
    .await;
    assert!(matches!(
        got,
        Err(Error::Storage(rusqlite::Error::SqliteFailure(error, _)))
            if error.code == rusqlite::ErrorCode::DatabaseBusy
    ));
    assert_eq!(pending(&db), Some(token));
    assert_eq!(terminal_count(&db), 0);
}

#[tokio::test]
async fn exhausted_claim_work_capacity_still_revokes_and_refusal_is_uncertain() {
    let rig = Rig::new(true).await;
    let token = interrupted_claim(&rig);
    let capacity = rig.kernel.blocking.available_permits();
    let work = rig
        .kernel
        .blocking
        .clone()
        .try_acquire_many_owned(capacity.try_into().unwrap())
        .unwrap();
    let probation_capacity = rig.kernel.probation.available_permits();

    for (outcome, expected) in [
        (rig.revoke_reply(), Error::Full),
        (
            json!({"version":1,"ok":false,"error":{"code":"permission_denied","retryable":false}}),
            Error::Unavailable,
        ),
    ] {
        let got = reserved_after_claim_failure(&rig, check_without_sampling(&rig), outcome, || {
            assert_eq!(rig.kernel.blocking.available_permits(), 0);
            assert_eq!(
                rig.kernel.probation.available_permits(),
                probation_capacity - 1
            );
        })
        .await;
        match expected {
            Error::Full => assert!(matches!(got, Err(Error::Full)), "{got:?}"),
            Error::Unavailable => assert!(matches!(got, Err(Error::Unavailable)), "{got:?}"),
            _ => unreachable!(),
        }
        assert_eq!(rig.kernel.probation.available_permits(), probation_capacity);
        assert_eq!(pending(&rig.db()), Some(token.clone()));
        assert_eq!(terminal_count(&rig.db()), 0);
    }
    drop(work);
    assert_eq!(rig.kernel.blocking.available_permits(), capacity);
}

#[derive(Debug, PartialEq, Eq)]
struct Life {
    state: String,
    generation: String,
    live: Option<String>,
    pending: Option<String>,
}

fn lifecycle_row(db: &Connection) -> Life {
    db.query_row(
        "SELECT state,generation,live_commit,proposal FROM promotion_state",
        [],
        |r| {
            Ok(Life {
                state: r.get(0)?,
                generation: r.get(1)?,
                live: r.get(2)?,
                pending: r.get(3)?,
            })
        },
    )
    .unwrap()
}

fn proposal_phase(db: &Connection, proposal: &str) -> String {
    db.query_row(
        "SELECT state FROM promotion_proposals WHERE id=?1",
        [proposal],
        |r| r.get(0),
    )
    .unwrap()
}

fn count(db: &Connection, table: &str) -> i64 {
    db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

fn assert_no_lkg(db: &Connection) {
    assert_eq!(count(db, "promotion_lkg_snapshots"), 0);
    assert_eq!(count(db, "promotion_lkg_current"), 0);
}

async fn start(rig: &Rig) {
    let now = rig.now.load(Ordering::SeqCst);
    let ordinary = rig.ordinary(rig.health(1, now, 0));
    assert!(matches!(
        rig.begin().await.unwrap(),
        SupervisionDecision::Observing
    ));
    ordinary.await.unwrap();
}

async fn approach_expiry(rig: &Rig, kernel: &Kernel) -> Value {
    let started = rig.now.load(Ordering::SeqCst);
    for i in 1..=11 {
        let now = started + i * 90;
        rig.now.store(now, Ordering::SeqCst);
        let ordinary = rig.ordinary(rig.health(i + 1, now, i));
        assert!(matches!(
            rig.check(kernel).await.unwrap(),
            SupervisionDecision::Observing
        ));
        ordinary.await.unwrap();
    }
    let expiry = started + 1000;
    rig.now.store(expiry, Ordering::SeqCst);
    rig.health(13, expiry, 12)
}

async fn install_replacement(rig: &Rig, kernel: &Kernel) -> Result<()> {
    kernel
        .install_policy(
            wire::encode(&policy(&rig.binding.target, "b")).unwrap(),
            Some("a".repeat(32)),
        )
        .await
}

async fn propose_next(rig: &Rig, kernel: &Kernel, revision: &str) -> Value {
    let mut prop = propose(&rig.binding.target, "3");
    prop["expected_generation"] = json!(rig.binding.generation);
    prop["base"] = json!(rig.binding.commit);
    prop["policy_revision"] = json!(revision.repeat(32));
    prop["gates"][0]["base"] = json!(rig.binding.commit);
    prop["gates"][0]["policy_revision"] = json!(revision.repeat(32));
    fixture::request(kernel, caller(), &prop).await
}

#[tokio::test]
async fn authenticated_begin_publishes_exact_live_candidate_and_keeps_original_receipts() {
    let rig = Rig::new(true).await;
    let mut db = rig.db();
    let before = lifecycle_row(&db);
    let guard_tx = db.transaction().unwrap();
    let (_, receipt) = applied_dispatch(&guard_tx, &rig.supervisor.operation).unwrap();
    guard_tx.commit().unwrap();
    let admission_receipt = |db: &Connection| -> Vec<u8> {
        db.query_row(
            "SELECT response FROM promotion_receipts WHERE id=?1",
            ["2".repeat(32)],
            |r| r.get(0),
        )
        .unwrap()
    };
    let admitted = admission_receipt(&db);
    start(&rig).await;
    let after = lifecycle_row(&db);
    assert_eq!(after.state, "probation");
    assert_eq!(after.generation, before.generation);
    assert_eq!(after.live.as_deref(), Some(rig.binding.commit.as_str()));
    assert_eq!(after.pending, before.pending);
    assert_eq!(
        proposal_phase(&db, after.pending.as_deref().unwrap()),
        "probation"
    );
    assert_eq!(admission_receipt(&db), admitted);
    let tx = db.transaction().unwrap();
    let (attempt, after_receipt) = applied_dispatch(&tx, &rig.supervisor.operation).unwrap();
    assert_eq!(after_receipt, receipt);
    assert_eq!(attempt.request().unwrap(), rig.request);
    assert_no_lkg(&tx);
}

#[tokio::test]
async fn stable_retains_full_code_and_original_evidence_at_uint64_max_across_reopen() {
    let rig = Rig::new_at(true, u64::MAX - 1).await;
    start(&rig).await;
    let kernel = rig.open();
    let final_health = approach_expiry(&rig, &kernel).await;
    let ordinary = rig.ordinary(final_health.clone());
    assert!(matches!(
        rig.check(&kernel).await.unwrap(),
        SupervisionDecision::Stable
    ));
    ordinary.await.unwrap();
    drop(kernel);
    let reopened = rig.open();
    let db = rig.db();
    let state = lifecycle_row(&db);
    assert_eq!(state.state, "stable");
    assert_eq!(state.generation, u64::MAX.to_string());
    assert_eq!(state.live.as_deref(), Some(rig.binding.commit.as_str()));
    assert_eq!(state.pending, None);
    let retained = db.query_row(
        "SELECT s.operation,s.proposal,s.commit_hash,s.files,p.policy,p.applied,h.health,r.reply
         FROM promotion_lkg_current c JOIN promotion_lkg_snapshots s USING(target,generation)
         JOIN promotion_outbox o ON o.operation_id=s.operation AND o.proposal=s.proposal
         JOIN promotion_probation_pins p USING(operation)
         JOIN promotion_probation_history h ON h.operation=s.operation AND h.token=s.health_token AND h.decision='stable'
         JOIN promotion_dispatch_receipts r ON r.operation_id=s.operation AND r.terminal=1",
        [],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?,
            r.get::<_, Vec<u8>>(3)?, r.get::<_, Vec<u8>>(4)?, r.get::<_, Vec<u8>>(5)?,
            r.get::<_, Vec<u8>>(6)?, r.get::<_, Vec<u8>>(7)?)),
    ).unwrap();
    assert_eq!(retained.0, rig.supervisor.operation);
    assert_eq!(proposal_phase(&db, &retained.1), "stable");
    assert_eq!(retained.2, rig.binding.commit);
    // The patch only deletes legacy.txt. The full snapshot still carries the inherited executable.
    assert_eq!(
        rig.applied["result"]["code"]["patch"]["files"],
        json!([{"path":"legacy.txt"}])
    );
    assert_eq!(
        retained.3,
        dispatch_check::encode_base(&fixture_files()).unwrap()
    );
    assert_eq!(
        wire::decode(&retained.4).unwrap(),
        policy(&rig.binding.target, "a")
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&retained.5).unwrap()["result"],
        rig.applied["result"]
    );
    let retained_health = serde_json::from_slice::<Value>(&retained.6).unwrap();
    assert_eq!(retained_health["result"], final_health["result"]);
    assert_eq!(
        retained_health["result"]["generation"].as_u64(),
        Some(u64::MAX)
    );
    assert_eq!(wire::decode(&retained.7).unwrap(), rig.reply);
    assert!(matches!(rig.check(&reopened).await, Err(Error::Denied)));
    assert_eq!(count(&db, "promotion_lkg_snapshots"), 1);
    assert_eq!(pending(&db), None);

    db.execute_batch("PRAGMA recursive_triggers=OFF").unwrap();
    for sql in [
        "REPLACE INTO promotion_lkg_snapshots SELECT * FROM promotion_lkg_snapshots",
        "REPLACE INTO promotion_lkg_snapshots SELECT target,generation,'other',proposal,commit_hash,'other',files FROM promotion_lkg_snapshots",
        "REPLACE INTO promotion_lkg_snapshots SELECT 'other','1',operation,proposal,commit_hash,'other',files FROM promotion_lkg_snapshots",
        "REPLACE INTO promotion_lkg_snapshots SELECT 'other','1','other',proposal,commit_hash,health_token,files FROM promotion_lkg_snapshots",
        "UPDATE OR REPLACE promotion_lkg_snapshots SET files=x'7b7d'",
        "DELETE FROM promotion_lkg_snapshots",
        "INSERT OR REPLACE INTO promotion_lkg_snapshots(rowid,target,generation,operation,proposal,commit_hash,health_token,files)
         SELECT 1,'other','1','other',proposal,commit_hash,'other',files FROM promotion_lkg_snapshots",
        "INSERT OR REPLACE INTO promotion_outbox(rowid,operation_id,target,proposal,generation,actor,context,intent,bundle)
         SELECT rowid,'other',target,proposal,generation,actor,context,intent,bundle FROM promotion_outbox",
        "INSERT OR REPLACE INTO promotion_probation_pins(rowid,operation,policy,applied)
         SELECT rowid,'other',policy,applied FROM promotion_probation_pins",
    ] {
        assert!(db.execute(sql, []).is_err(), "{sql}");
    }
}

#[tokio::test]
async fn stable_provenance_requires_complete_original_custody_after_reopen() {
    use super::super::installed_basis::stable_provenance;
    let rig = Rig::new(true).await;
    let applied = &rig.applied["result"];
    let files = fixture_files();
    let device = rig.device.to_string();
    let mut db = rig.db();
    // An original applied receipt is not stable evaluation evidence.
    assert!(stable_provenance(&db.transaction().unwrap(), &device, applied, &files).is_err());
    start(&rig).await;
    assert!(stable_provenance(&db.transaction().unwrap(), &device, applied, &files).is_err());
    let kernel = rig.open();
    let final_health = approach_expiry(&rig, &kernel).await;
    let ordinary = rig.ordinary(final_health);
    assert!(matches!(
        rig.check(&kernel).await.unwrap(),
        SupervisionDecision::Stable
    ));
    ordinary.await.unwrap();
    drop(db);
    let mut db = rig.db();
    // Deliberate missing-link probes below must reach the provenance checker,
    // not stop first at SQLite's normal referential-integrity protection.
    db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
    let tx = db.transaction().unwrap();
    stable_provenance(&tx, &device, applied, &files).unwrap();
    // Same code tree is insufficient if generation/operation/receipt/scope or
    // complete lineage differs; omitted tickets must not become JSON null.
    for (pointer, value) in [
        ("/generation", json!(rig.binding.generation + 1)),
        ("/code/operation_id", json!("f".repeat(32))),
        ("/code/scope/actor", json!("other")),
        ("/code/scope/ticket", Value::Null),
        ("/receipt/state", json!("queued")),
        ("/boundary/operation_id", json!("f".repeat(32))),
        ("/record_offset", json!(0)),
        (
            "/initial/router",
            json!(SecretKey::generate().public().to_string()),
        ),
    ] {
        let mut changed = applied.clone();
        if pointer == "/code/scope/ticket" {
            changed["code"]["scope"]["ticket"] = value;
        } else {
            *changed.pointer_mut(pointer).unwrap() = value;
        }
        assert!(
            stable_provenance(&tx, &device, &changed, &files).is_err(),
            "{pointer}"
        );
    }
    let mut different_files = files.clone();
    different_files.insert("extra".into(), "01".into());
    assert!(stable_provenance(&tx, &device, applied, &different_files).is_err());
    assert!(
        stable_provenance(
            &tx,
            &SecretKey::generate().public().to_string(),
            applied,
            &files
        )
        .is_err()
    );
    // Each historical link is mandatory. Transaction-local corruption probes
    // remove guards explicitly, then roll back both data and guard changes.
    for table in [
        "promotion_lkg_current",
        "promotion_lkg_snapshots",
        "promotion_probation_history",
        "promotion_probation_pins",
        "promotion_probation_checks",
        "promotion_proposals",
        "promotion_outbox",
        "promotion_outbox_commitments",
        "promotion_outbox_bases",
        "promotion_dispatch_attempts",
        "promotion_dispatch_receipts",
    ] {
        tx.execute_batch("SAVEPOINT corrupt").unwrap();
        let triggers: Vec<String> = tx
            .prepare("SELECT name FROM sqlite_master WHERE type='trigger' AND tbl_name=?1")
            .unwrap()
            .query_map([table], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        for trigger in triggers {
            tx.execute_batch(&format!("DROP TRIGGER {trigger}"))
                .unwrap();
        }
        tx.execute(&format!("DELETE FROM {table}"), []).unwrap();
        assert!(
            stable_provenance(&tx, &device, applied, &files).is_err(),
            "missing {table}"
        );
        tx.execute_batch("ROLLBACK TO corrupt; RELEASE corrupt")
            .unwrap();
        stable_provenance(&tx, &device, applied, &files).unwrap();
    }
}

#[tokio::test]
async fn initial_health_requires_running_with_an_enabled_gate_before_live_publication() {
    for (field, value) in [("output_lease_state", "closed"), ("lifecycle", "stopped")] {
        let rig = Rig::new(true).await;
        let db = rig.db();
        let before = lifecycle_row(&db);
        let mut health = rig.health(1, INITIAL_MS, 0);
        health["result"][field] = json!(value);
        let ordinary = rig.ordinary(health);
        let decision = rig.begin();
        tokio::pin!(decision);
        let (stream, request) = tokio::select! {
            result = &mut decision => panic!("begin completed before containment: {result:?}"),
            accepted = read(&rig.reserved) => accepted,
        };
        assert_eq!(request["method"], "revoke_output_lease");
        assert_eq!(lifecycle_row(&db), before);
        assert_eq!(terminal_count(&db), 0);
        assert_no_lkg(&db);
        send(stream, &request, rig.revoke_reply()).await;
        assert!(matches!(
            decision.await.unwrap(),
            SupervisionDecision::RollbackRequired(_)
        ));
        ordinary.await.unwrap();
        let after = lifecycle_row(&db);
        assert_eq!(after.state, "rollback_required");
        assert_eq!(after.live, before.live);
        assert_eq!(after.pending, before.pending);
        assert_eq!(
            proposal_phase(&db, after.pending.as_deref().unwrap()),
            "rollback_required"
        );
        assert_no_lkg(&db);
    }
}

#[tokio::test]
async fn probation_and_rollback_required_block_policy_replacement_and_next_proposal() {
    let rig = Rig::new(true).await;
    start(&rig).await;
    let reopened = rig.open();
    assert!(matches!(
        install_replacement(&rig, &reopened).await,
        Err(Error::Conflict(_))
    ));
    rig.now.store(INITIAL_MS + 100, Ordering::SeqCst);
    let ordinary = rig.ordinary(rig.health(2, INITIAL_MS + 100, 1));
    let reserved = rig.reserved(rig.revoke_reply(), true);
    assert!(matches!(
        rig.check(&reopened).await.unwrap(),
        SupervisionDecision::RollbackRequired(_)
    ));
    ordinary.await.unwrap();
    reserved.await.unwrap();
    let db = rig.db();
    let after = lifecycle_row(&db);
    assert_eq!(after.state, "rollback_required");
    assert_eq!(after.live.as_deref(), Some(rig.binding.commit.as_str()));
    assert_eq!(
        proposal_phase(&db, after.pending.as_deref().unwrap()),
        "rollback_required"
    );
    assert!(matches!(
        install_replacement(&rig, &reopened).await,
        Err(Error::Conflict(_))
    ));
    assert_eq!(
        propose_next(&rig, &reopened, "a").await["error"]["code"],
        "conflict"
    );
    assert_eq!(lifecycle_row(&db), after);
    assert_no_lkg(&db);
}

#[tokio::test]
async fn stable_allows_policy_replacement_and_next_proposal_against_the_candidate() {
    let rig = Rig::new(true).await;
    start(&rig).await;
    let health = approach_expiry(&rig, &rig.kernel).await;
    let ordinary = rig.ordinary(health);
    assert!(matches!(
        rig.check(&rig.kernel).await.unwrap(),
        SupervisionDecision::Stable
    ));
    ordinary.await.unwrap();
    let reopened = rig.open();
    install_replacement(&rig, &reopened).await.unwrap();
    assert_eq!(
        propose_next(&rig, &reopened, "b").await["result"]["state"],
        "proposed"
    );
    let db = rig.db();
    assert_eq!(
        lifecycle_row(&db).live.as_deref(),
        Some(rig.binding.commit.as_str())
    );
    assert_eq!(count(&db, "promotion_lkg_snapshots"), 1);
    assert_eq!(count(&db, "promotion_lkg_current"), 1);
}

#[tokio::test]
async fn stale_observation_fences_without_overwriting_independent_newer_lifecycle() {
    let rig = Rig::new(true).await;
    start(&rig).await;
    let reopened = rig.open();
    let health = approach_expiry(&rig, &reopened).await;
    let check = rig.check(&reopened);
    tokio::pin!(check);
    let (stream, request) = tokio::select! {
        result = &mut check => panic!("check completed before attestation: {result:?}"),
        accepted = read(&rig.ordinary) => accepted,
    };
    send(stream, &request, rig.applied.clone()).await;
    let (stream, request) = read(&rig.ordinary).await;
    assert_eq!(request["method"], "observe_health");
    let db = rig.db();
    let original = lifecycle_row(&db).pending.unwrap();
    // Inject only lifecycle state on another connection, with the old check in flight.
    let newer = "e".repeat(32);
    let live = "d".repeat(64);
    db.execute(
        "INSERT INTO promotion_proposals SELECT ?1,target,actor,context,input,wasm,signature_ref,'activating'
         FROM promotion_proposals WHERE id=?2",
        params![newer, original],
    ).unwrap();
    db.execute(
        "UPDATE promotion_state SET generation='3',state='activating',proposal=?1,live_commit=?2",
        params![newer, live],
    )
    .unwrap();
    let expected = lifecycle_row(&db);
    send(stream, &request, health).await;
    let reserved = rig.reserved(rig.revoke_reply(), true);
    assert!(matches!(check.await, Err(Error::Denied)));
    reserved.await.unwrap();
    assert_eq!(lifecycle_row(&db), expected);
    assert_eq!(proposal_phase(&db, &newer), "activating");
    assert_eq!(proposal_phase(&db, &original), "probation");
    assert_no_lkg(&db);
}

#[tokio::test]
async fn partial_begin_state_or_pins_fault_fences_and_keeps_guard_without_publishing_live() {
    for injection in [
        "CREATE TRIGGER fault BEFORE INSERT ON promotion_probation_pins BEGIN SELECT RAISE(IGNORE); END",
        "CREATE TRIGGER fault BEFORE UPDATE ON promotion_proposals WHEN NEW.state='probation'
         BEGIN SELECT RAISE(ABORT,'proposal write fault'); END",
    ] {
        let rig = Rig::new(true).await;
        let db = rig.db();
        let before = lifecycle_row(&db);
        db.execute_batch(injection).unwrap();
        let ordinary = rig.ordinary(rig.health(1, INITIAL_MS, 0));
        let check = rig.begin();
        tokio::pin!(check);
        let (stream, request) = tokio::select! {
            result = &mut check => panic!("check completed before reserved ACK: {result:?}"),
            accepted = read(&rig.reserved) => accepted,
        };
        assert_eq!(request["method"], "revoke_output_lease");
        let token = pending(&db).unwrap();
        assert_eq!(lifecycle_row(&db), before);
        assert_eq!(count(&db, "promotion_probation_pins"), 0);
        assert_eq!(count(&db, "promotion_probation_history"), 0);
        assert_no_lkg(&db);
        send(stream, &request, rig.revoke_reply()).await;
        assert!(matches!(check.await, Err(Error::Unavailable)));
        ordinary.await.unwrap();
        let after = lifecycle_row(&db);
        assert_eq!(after.state, "rollback_required");
        assert_eq!(after.live, before.live);
        assert_eq!(after.pending, before.pending);
        assert_eq!(
            proposal_phase(&db, after.pending.as_deref().unwrap()),
            "rollback_required"
        );
        assert_eq!(pending(&db), Some(token));
        assert_eq!(terminal_count(&db), 1);
        assert_eq!(count(&db, "promotion_probation_pins"), 0);
        assert_no_lkg(&db);
    }
}

#[tokio::test]
async fn stable_audit_snapshot_or_pointer_fault_rolls_back_every_write_before_reserved_ack() {
    for injection in [
        "CREATE TRIGGER fault BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.outcome')='stable'
         BEGIN SELECT RAISE(ABORT,'stable audit fault'); END",
        "CREATE TRIGGER fault BEFORE INSERT ON promotion_lkg_snapshots BEGIN SELECT RAISE(ABORT,'snapshot fault'); END",
        "CREATE TRIGGER fault BEFORE INSERT ON promotion_lkg_current BEGIN SELECT RAISE(IGNORE); END",
    ] {
        let rig = Rig::new(true).await;
        start(&rig).await;
        let reopened = rig.open();
        let health = approach_expiry(&rig, &reopened).await;
        let db = rig.db();
        let before = lifecycle_row(&db);
        let history = count(&db, "promotion_probation_history");
        let audit = count(&db, "audit");
        db.execute_batch(injection).unwrap();
        let ordinary = rig.ordinary(health);
        let check = rig.check(&reopened);
        tokio::pin!(check);
        let (stream, request) = tokio::select! {
            result = &mut check => panic!("check completed before reserved ACK: {result:?}"),
            accepted = read(&rig.reserved) => accepted,
        };
        assert_eq!(request["method"], "revoke_output_lease");
        let token = pending(&db).unwrap();
        assert_eq!(lifecycle_row(&db), before);
        assert_eq!(proposal_phase(&db, before.pending.as_deref().unwrap()), "probation");
        assert_eq!(count(&db, "promotion_probation_history"), history);
        assert_eq!(count(&db, "audit"), audit);
        assert_no_lkg(&db);

        send(stream, &request, rig.revoke_reply()).await;
        assert!(matches!(check.await, Err(Error::Unavailable)));
        ordinary.await.unwrap();
        let after = lifecycle_row(&db);
        assert_eq!(after.state, "rollback_required");
        assert_eq!(after.live, before.live);
        assert_eq!(after.pending, before.pending);
        assert_eq!(proposal_phase(&db, after.pending.as_deref().unwrap()), "rollback_required");
        assert_eq!(pending(&db), Some(token));
        assert_eq!(terminal_count(&db), 1);
        assert_eq!(count(&db, "promotion_probation_history"), history + 1);
        assert_eq!(count(&db, "audit"), audit + 1);
        assert_no_lkg(&db);
    }
}

#[tokio::test]
async fn loss_of_dispatch_eligibility_during_initial_health_prevents_publication() {
    let rig = Rig::new(true).await;
    let db = rig.db();
    let before = lifecycle_row(&db);
    let check = rig.begin();
    tokio::pin!(check);
    let (stream, request) = tokio::select! {
        result = &mut check => panic!("begin completed before attestation: {result:?}"),
        accepted = read(&rig.ordinary) => accepted,
    };
    send(stream, &request, rig.applied.clone()).await;
    let (stream, request) = read(&rig.ordinary).await;
    assert_eq!(request["method"], "observe_health");
    // Revoke through a different Kernel while the ordinary socket is waiting.
    rig.open().revoke_peer(rig.device).await.unwrap();
    send(stream, &request, rig.health(1, INITIAL_MS, 0)).await;
    let reserved = rig.reserved(rig.revoke_reply(), true);
    assert!(matches!(
        check.await.unwrap(),
        SupervisionDecision::RollbackRequired(_)
    ));
    reserved.await.unwrap();
    let after = lifecycle_row(&db);
    assert_eq!(after.state, "rollback_required");
    assert_eq!(after.live, before.live);
    assert_eq!(after.pending, before.pending);
    assert_no_lkg(&db);
}

#[tokio::test]
async fn latest_lkg_advances_on_second_stable_only_and_keeps_first_snapshot() {
    for second_stable in [false, true] {
        let mut rig = Rig::new(true).await;
        start(&rig).await;
        let health = approach_expiry(&rig, &rig.kernel).await;
        let ordinary = rig.ordinary(health);
        assert!(matches!(
            rig.check(&rig.kernel).await.unwrap(),
            SupervisionDecision::Stable
        ));
        ordinary.await.unwrap();
        let first_operation = rig.supervisor.operation.clone();
        let mut db = rig.db();
        let latest = |db: &Connection| -> String {
            db.query_row(
                "SELECT s.operation FROM promotion_lkg_current JOIN promotion_lkg_snapshots s USING(target,generation)",
                [],
                |r| r.get(0),
            ).unwrap()
        };
        assert_eq!(latest(&db), first_operation);
        let proposed = propose_next(&rig, &rig.kernel, "a").await;
        assert_eq!(proposed["result"]["state"], "proposed");
        let proposal = proposed["result"]["proposal_id"].as_str().unwrap();
        let promote = json!({"version":"0.1","correlation_id":"4".repeat(32),"op":"promote",
            "coglet":rig.binding.target,"proposal_id":proposal,"expected_generation":rig.binding.generation});
        let reply = rig
            .kernel
            .promotion_request(
                caller(),
                wire::encode(&promote).unwrap(),
                Arc::new(FixtureAuthority),
            )
            .await
            .unwrap();
        assert_eq!(
            wire::decode(&reply).unwrap()["result"]["state"],
            "activating"
        );
        let op: String = db
            .query_row(
                "SELECT operation_id FROM promotion_unsigned_intents_v1 WHERE proposal=?1",
                [proposal],
                |r| r.get(0),
            )
            .unwrap();
        let (bundle, request, reply) = scripted_dispatch(
            &mut db,
            rig.hub,
            rig.device,
            &rig.binding.target,
            &op,
            true,
            Signer(fixture_files()),
        );
        rig.binding.generation += 1;
        rig.supervisor = ProbationSupervisor::new(
            &op,
            rig.device,
            AppliedClient::new(rig.binding.clone()).unwrap(),
            emergency(&rig.binding).unwrap(),
        )
        .unwrap();
        let a = &mut rig.applied["result"];
        a["generation"] = json!(rig.binding.generation);
        a["code"]["patch"] = wire::decode(&bundle).unwrap();
        a["code"]["operation_id"] = json!(op);
        a["code"]["intent"] = json!(PatchOperation::new(rig.hub, &request).unwrap().intent());
        a["boundary"]["operation_id"] = json!(op);
        a["receipt"] = reply["result"].clone();
        let second_start = rig.now.fetch_add(1, Ordering::SeqCst) + 1;
        start(&rig).await;
        assert_eq!(latest(&db), first_operation);
        let kernel = rig.open();
        if second_stable {
            let health = approach_expiry(&rig, &kernel).await;
            let ordinary = rig.ordinary(health);
            assert!(matches!(
                rig.check(&kernel).await.unwrap(),
                SupervisionDecision::Stable
            ));
            ordinary.await.unwrap();
            assert_eq!(latest(&db), op);
            assert_eq!(count(&db, "promotion_lkg_snapshots"), 2);
        } else {
            let now = second_start + 100;
            rig.now.store(now, Ordering::SeqCst);
            let ordinary = rig.ordinary(rig.health(2, now, 1));
            let reserved = rig.reserved(rig.revoke_reply(), true);
            assert!(matches!(
                rig.check(&kernel).await.unwrap(),
                SupervisionDecision::RollbackRequired(_)
            ));
            ordinary.await.unwrap();
            reserved.await.unwrap();
            assert_eq!(latest(&db), first_operation);
            assert_eq!(count(&db, "promotion_lkg_snapshots"), 1);
        }
        let original: Vec<u8> = db
            .query_row(
                "SELECT files FROM promotion_lkg_snapshots WHERE operation=?1",
                [&first_operation],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            original,
            dispatch_check::encode_base(&fixture_files()).unwrap()
        );
    }
}
