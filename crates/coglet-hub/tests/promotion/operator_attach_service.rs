//! ADR-0047 authenticated finite attach service: real local socket, real iroh
//! sessions, Kernel/Authority scope intersections, bounded slots, deadlines,
//! revocation and restart fail-closed. The device is a protocol fixture that
//! records every downstream call; the unmodified runtime/CLI qualification is a
//! separate named gate and is NOT claimed here.
#![cfg(target_os = "linux")]
use coglet_hub::{
    Kernel, Registration,
    operator::{
        server,
        service::{ObservationMapping, ObservationPolicy, Provisioning, Service},
        socket::{OperatorSocket, StateLock},
    },
};
use coglet_mock::lifecycle::LifecyclePeer;
use coglet_proto::{
    authority::Grant,
    signing,
    transport::{ALPN, ManageError, ManageStream, OperationHandler, RequestContext},
};
use iroh::{Endpoint, EndpointId, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const NOW: u64 = 1_800_000_000;
const LOG: &[u8] = b"abcdef";
const METHODS: [&str; 2] = ["manage.read", "manage.tail_log"];

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_peer_revoke_private_purge_is_atomic_before_any_retry() {
    let r = rig(std_policy, true).await;
    let req = read(24, r.device, &r.target, "/logs/a.jsonl", 5000);
    let original = call(&r.root, &req).await;
    assert_eq!(original["receipt"]["state"], "applied");
    let db = rusqlite::Connection::open(r.root.join("kernel.db")).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_private_purge BEFORE UPDATE ON operator_private WHEN NEW.state='purged' BEGIN SELECT RAISE(ABORT,'test purge failure'); END;").unwrap();
    assert!(r.kernel.revoke_peer(r.device).await.is_err());
    let enrolled: i64 = db
        .query_row("SELECT count(*) FROM proto_peers", [], |r| r.get(0))
        .unwrap();
    assert_eq!(enrolled, 1, "purge failure rolled back authority deletion");
    assert_eq!(call(&r.root, &req).await, original);
    db.execute_batch("DROP TRIGGER refuse_private_purge")
        .unwrap();
    r.kernel.revoke_peer(r.device).await.unwrap();
    let (state, payload, reserved): (String, Option<String>, i64) = db
        .query_row(
            "SELECT state,payload,reserved FROM operator_private",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        (state.as_str(), payload, reserved),
        ("purged", None, 0),
        "no retry needed"
    );
    let saved: String = db
        .query_row("SELECT response FROM operator_operations", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&saved).unwrap()["receipt"],
        original["receipt"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_postread_store_failure_same_epoch_never_resamples() {
    let r = rig(std_policy, true).await;
    let db = rusqlite::Connection::open(r.root.join("kernel.db")).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_private_commit BEFORE UPDATE ON operator_private WHEN NEW.state='committed' BEGIN SELECT RAISE(ABORT,'test commit failure'); END;").unwrap();
    let req = read(25, r.device, &r.target, "/logs/a.jsonl", 5000);
    let first = call(&r.root, &req).await;
    assert_eq!(first["receipt"]["state"], "queued", "{first}");
    db.execute_batch("DROP TRIGGER refuse_private_commit")
        .unwrap();
    let failed = call(&r.root, &req).await;
    assert_eq!(failed["receipt"]["state"], "failed", "{failed}");
    assert_eq!(failed["error"]["code"], "unavailable");
    assert!(failed["result"].is_null());
    assert_eq!(r.fixture.reads.load(Ordering::SeqCst), 1);
    let reserved: i64 = db
        .query_row("SELECT sum(reserved) FROM operator_private", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(reserved, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_concurrent_exact_retry_and_capacity_nondisclosure() {
    let r = rig(std_policy, true).await;
    r.fixture.delay_ms.store(500, Ordering::SeqCst);
    let req = read(26, r.device, &r.target, "/logs/a.jsonl", 5000);
    let first = {
        let s = r.service.clone();
        let req = req.clone();
        let uid = r.uid;
        tokio::spawn(async move { local(&s, uid, &req).await })
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        while r.fixture.reads.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let denied = call(
        &r.root,
        &read(27, r.device, &r.target, "/logs/foreign.jsonl", 1000),
    )
    .await;
    assert_eq!(
        denied["error"]["code"], "permission_denied",
        "not a capacity oracle: {denied}"
    );
    let retry = local(&r.service, r.uid, &req).await;
    assert_eq!(retry, first.await.unwrap());
    assert_eq!(r.fixture.reads.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_credit_denial_cancels_stream_and_releases_transfer_slot() {
    let r = rig(std_policy, true).await;
    let envelope = |id: u8| {
        json!({"method":"manage.tail_log","target":r.target,
        "correlation_id":format!("{id:02x}").repeat(16),"timeout_ms":500,
        "context":{"actor":std_policy(&r.target,r.device,r.uid).actor},"params":{"from_offset":0}})
    };
    let callbacks = AtomicUsize::new(0);
    let denied = r
        .session
        .tail_log_authorized(envelope(28), || async {
            callbacks.fetch_add(1, Ordering::SeqCst);
            Err(coglet_proto::transport::TransportError(
                "credit denied".into(),
            ))
        })
        .await;
    assert!(denied.is_err());
    assert_eq!(callbacks.load(Ordering::SeqCst), 1);
    assert_eq!(
        r.fixture.log_reads.load(Ordering::SeqCst),
        0,
        "no bytes authorized"
    );
    // Reuse capacity repeatedly: a cancelled stream never keeps a scheduler
    // permit or credit window alive (two-transfer cap is intentionally unchanged).
    for id in [29, 30, 31] {
        let t = r
            .session
            .tail_log_authorized(envelope(id), || async {
                callbacks.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(t.chunks.concat(), LOG);
        assert_eq!(t.terminal["result"]["next_offset"], 6);
    }
    assert_eq!(callbacks.load(Ordering::SeqCst), 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_grant_revoke_purges_only_affected_method_in_transaction() {
    let r = rig(std_policy, true).await;
    let req = read(32, r.device, &r.target, "/logs/a.jsonl", 5000);
    assert_eq!(call(&r.root, &req).await["receipt"]["state"], "applied");
    let tailreq = tail(33, r.device, &r.target, 2000);
    assert_eq!(call(&r.root, &tailreq).await["receipt"]["state"], "applied");
    let provisioning = serde_json::from_value(
        json!({"uid":r.uid,"actor":std_policy(&r.target,r.device,r.uid).actor,
        "operations":["grant.revoke"],"max_window_ms":0,"grants":[{"peer":r.device.to_string(),
        "method":"manage.read","target":r.target,"max_expires_unix_s":NOW+10000}]}),
    )
    .unwrap();
    let service = Service::new(r.kernel.clone(), r.uid, provisioning).unwrap();
    let revoke = json!({"version":"local-1","operation_id":"34".repeat(16),"timeout_ms":5000,
        "op":"grant.revoke","params":{"peer":r.device.to_string(),"method":"manage.read",
        "target":r.target,"generation":2}});
    let result = local(&service, r.uid, &revoke).await;
    assert_eq!(result["receipt"]["state"], "applied", "{result}");
    let db = rusqlite::Connection::open(r.root.join("kernel.db")).unwrap();
    let states: Vec<String> = db
        .prepare("SELECT state FROM operator_private ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        states,
        ["purged", "committed"],
        "method scopes stay independent; no retry needed"
    );
    assert_eq!(call(&r.root, &tailreq).await["receipt"]["state"], "applied");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_mapping_retirement_purge_rollback_and_old_service_fence() {
    let r = rig(std_policy, true).await;
    let req = read(35, r.device, &r.target, "/logs/a.jsonl", 5000);
    let original = call(&r.root, &req).await;
    assert_eq!(original["receipt"]["state"], "applied");
    let db = rusqlite::Connection::open(r.root.join("kernel.db")).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_retirement BEFORE DELETE ON operator_observation_policy BEGIN SELECT RAISE(ABORT,'test retirement failure'); END;").unwrap();
    assert!(r.kernel.retire_observation_policy(r.uid).await.is_err());
    assert_eq!(
        call(&r.root, &req).await,
        original,
        "failed retirement did not purge"
    );
    db.execute_batch("DROP TRIGGER refuse_retirement").unwrap();
    r.kernel.retire_observation_policy(r.uid).await.unwrap();
    let active: i64 = db
        .query_row(
            "SELECT count(*) FROM operator_observation_policy",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let state: String = db
        .query_row("SELECT state FROM operator_private", [], |r| r.get(0))
        .unwrap();
    assert_eq!((active, state.as_str()), (0, "purged"));
    let fresh = read(36, r.device, &r.target, "/logs/a.jsonl", 5000);
    assert_eq!(
        call(&r.root, &fresh).await["error"]["code"],
        "permission_denied",
        "old in-memory policy cannot resurrect retired mapping"
    );
    assert_eq!(r.fixture.reads.load(Ordering::SeqCst), 1);
}

#[test]
fn operator_attach_mapping_digest_is_exact_and_unrelated_mapping_independent() {
    let d = SecretKey::generate().public();
    let target = format!("coglet:{}", SecretKey::generate().public());
    let mut p = std_policy(&target, d, 7);
    let original = p.mapping_digest(&p.mappings[0]);
    let mut other = p.mappings[0].clone();
    other.target = format!("coglet:{}", SecretKey::generate().public());
    p.mappings.push(other);
    assert_eq!(p.mapping_digest(&p.mappings[0]), original);
    p.mappings[0].read_paths.push("@step/1".into());
    assert_ne!(p.mapping_digest(&p.mappings[0]), original);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_purged_queued_original_stays_denied_after_reprovision() {
    let r = rig(std_policy, true).await;
    let db = rusqlite::Connection::open(r.root.join("kernel.db")).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_private_commit BEFORE UPDATE ON operator_private WHEN NEW.state='committed' BEGIN SELECT RAISE(ABORT,'test commit failure'); END;").unwrap();
    let req = read(37, r.device, &r.target, "/logs/a.jsonl", 5000);
    let first = call(&r.root, &req).await;
    assert_eq!(first["receipt"]["state"], "queued");
    db.execute_batch("DROP TRIGGER refuse_private_commit")
        .unwrap();
    r.kernel.retire_observation_policy(r.uid).await.unwrap();
    r.service.provision_observation().await.unwrap();
    let retried = call(&r.root, &req).await;
    assert_eq!(retried["error"]["code"], "permission_denied", "{retried}");
    assert!(retried["receipt"].is_null() && retried["result"].is_null());
    assert_eq!(r.fixture.reads.load(Ordering::SeqCst), 1);
    let saved: String = db
        .query_row("SELECT response FROM operator_operations", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&saved).unwrap()["receipt"],
        first["receipt"],
        "pre-disclosure denial never rewrites retained receipt"
    );
}

fn parsed(v: &Value) -> coglet_hub::operator::Request {
    coglet_hub::operator::Request::parse(&serde_json::to_vec(v).unwrap()).unwrap()
}
async fn local(service: &Service, uid: u32, value: &Value) -> Value {
    use coglet_hub::operator::{PeerIdentity, server::Handler};
    service
        .admit(
            PeerIdentity {
                uid,
                gid: None,
                pid: None,
            },
            parsed(value),
        )
        .await
        .unwrap()
        .response(tokio::time::Instant::now() + Duration::from_secs(10))
        .await
        .unwrap()
}
async fn alternate(r: &Rig, p: ObservationPolicy) -> Service {
    let s = Service::unprovisioned(r.kernel.clone())
        .with_observation(r.uid, p)
        .unwrap();
    s.attach(r.session.clone()).unwrap();
    s.provision_observation().await.unwrap();
    s
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_clock_uncertainty_preserves_original_private_bytes() {
    let r = rig(std_policy, true).await;
    let req = read(20, r.device, &r.target, "/logs/a.jsonl", 5000);
    let first = call(&r.root, &req).await;
    assert_eq!(first["receipt"]["state"], "applied", "{first}");
    r.clock.store(0, Ordering::SeqCst);
    let denied = call(&r.root, &req).await;
    assert!(denied["result"].is_null(), "{denied}");
    r.clock.store(NOW, Ordering::SeqCst);
    assert_eq!(
        call(&r.root, &req).await,
        first,
        "clock recovery returns ORIGINAL"
    );
    assert_eq!(r.fixture.reads.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_unrelated_policy_limits_do_not_retire_original() {
    let r = rig(std_policy, true).await;
    let req = read(21, r.device, &r.target, "/logs/a.jsonl", 5000);
    let first = call(&r.root, &req).await;
    assert_eq!(first["receipt"]["state"], "applied", "{first}");
    let mut p = std_policy(&r.target, r.device, r.uid);
    p.max_workers = 1;
    p.quota_bytes /= 2;
    assert_eq!(local(&alternate(&r, p).await, r.uid, &req).await, first);
    assert_eq!(r.fixture.reads.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_stale_original_purge_does_not_strand_new_basis() {
    let r = rig(std_policy, true).await;
    let old = read(22, r.device, &r.target, "/logs/a.jsonl", 5000);
    assert_eq!(call(&r.root, &old).await["receipt"]["state"], "applied");
    let mut p = std_policy(&r.target, r.device, r.uid);
    p.mappings[0].read_paths.push("/logs/b.jsonl".into());
    let s = Arc::new(alternate(&r, p).await);
    r.fixture.delay_ms.store(800, Ordering::SeqCst);
    let fresh = read(23, r.device, &r.target, "/logs/a.jsonl", 5000);
    let worker = {
        let s = s.clone();
        let req = fresh.clone();
        let uid = r.uid;
        tokio::spawn(async move { local(&s, uid, &req).await })
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        while r.fixture.reads.load(Ordering::SeqCst) < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let denied = local(&s, r.uid, &old).await;
    assert_eq!(denied["error"]["code"], "permission_denied", "{denied}");
    let result = worker.await.unwrap();
    assert_eq!(result["receipt"]["state"], "applied", "{result}");
    assert_eq!(local(&s, r.uid, &fresh).await, result);
}

/// Test-only delivery barrier AFTER genuine Service admission, BEFORE the
/// socket driver consumes its waiter. No production clock or fault seam.
#[derive(Default)]
struct DelayedWaiter {
    calls: AtomicUsize,
    admitted: tokio::sync::Notify,
    release: tokio::sync::Notify,
}
struct HeldHandler {
    service: Arc<Service>,
    gate: Arc<DelayedWaiter>,
}
impl server::Handler for HeldHandler {
    fn admit(
        &self,
        peer: coglet_hub::operator::PeerIdentity,
        request: coglet_hub::operator::Request,
    ) -> Pin<Box<dyn std::future::Future<Output = std::io::Result<server::Reply>> + Send + '_>>
    {
        Box::pin(async move {
            let reply = server::Handler::admit(self.service.as_ref(), peer, request).await?;
            if self.gate.calls.fetch_add(1, Ordering::SeqCst) == 1 {
                self.gate.admitted.notify_one();
                self.gate.release.notified().await;
            }
            Ok(reply)
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_delayed_exact_retry_rechecks_disclosure_after_retirement() {
    delayed_disclosure(false, true, "retire").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_delayed_terminal_retry_rechecks_disclosure_after_retirement() {
    delayed_disclosure(false, false, "retire").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_delayed_tail_retry_rechecks_disclosure_after_retirement() {
    delayed_disclosure(true, true, "retire").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_delayed_retry_clock_uncertainty_preserves_original() {
    delayed_disclosure(false, true, "clock").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_delayed_retry_expiry_purges_original() {
    delayed_disclosure(false, true, "expiry").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_delayed_retry_healthy_returns_original() {
    delayed_disclosure(false, true, "healthy").await;
}

async fn delayed_disclosure(is_tail: bool, queued: bool, change: &str) {
    let gate = Arc::new(DelayedWaiter::default());
    let r = rig_with_waiter(std_policy, true, Some(gate.clone())).await;
    r.fixture.hold_read.store(queued, Ordering::SeqCst);
    let req = if is_tail {
        tail(40, r.device, &r.target, 5000)
    } else {
        read(40, r.device, &r.target, "/logs/a.jsonl", 5000)
    };
    let first = {
        let (root, req) = (r.root.clone(), req.clone());
        tokio::spawn(async move { call(&root, &req).await })
    };
    let mut first = Some(first);
    let mut original = None;
    if queued {
        tokio::time::timeout(Duration::from_secs(5), r.fixture.read_entered.notified())
            .await
            .unwrap();
    } else {
        original = Some(first.take().unwrap().await.unwrap());
    }
    let retry = {
        let (root, req) = (r.root.clone(), req.clone());
        tokio::spawn(async move { call(&root, &req).await })
    };
    tokio::time::timeout(Duration::from_secs(5), gate.admitted.notified())
        .await
        .unwrap();
    // The retry is admitted (subscribed) but its socket has not consumed yet.
    let db = rusqlite::Connection::open(r.root.join("kernel.db")).unwrap();
    if queued {
        let row: String = db
            .query_row("SELECT response FROM operator_operations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&row).unwrap()["receipt"]["state"],
            "queued"
        );
        r.fixture.read_release.notify_one();
        original = Some(first.take().unwrap().await.unwrap());
    }
    let original = original.unwrap();
    assert_eq!(original["receipt"]["state"], "applied", "{original}");
    let before = r.fixture.reads.load(Ordering::SeqCst) + r.fixture.tails.load(Ordering::SeqCst);
    match change {
        "retire" => r.kernel.retire_observation_policy(r.uid).await.unwrap(),
        "clock" => r.clock.store(0, Ordering::SeqCst),
        "expiry" => r.clock.store(NOW + 20000, Ordering::SeqCst),
        _ => {}
    }
    gate.release.notify_one();
    let delayed = retry.await.unwrap();
    match change {
        "retire" | "expiry" => {
            assert_eq!(delayed["error"]["code"], "permission_denied", "{delayed}");
            assert!(
                delayed["receipt"].is_null() && delayed["result"].is_null(),
                "{delayed}"
            );
            let (state, payload): (String, Option<String>) = db
                .query_row("SELECT state,payload FROM operator_private", [], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .unwrap();
            assert_eq!((state.as_str(), payload), ("purged", None));
        }
        "clock" => {
            assert!(delayed["result"].is_null(), "{delayed}");
            r.clock.store(NOW, Ordering::SeqCst);
            assert_eq!(call(&r.root, &req).await, original, "ORIGINAL on recovery");
        }
        _ => assert_eq!(delayed, original),
    }
    assert_eq!(
        r.fixture.reads.load(Ordering::SeqCst) + r.fixture.tails.load(Ordering::SeqCst),
        before,
        "no resample"
    );
}

#[derive(Default)]
struct Device {
    reads: AtomicUsize,
    tails: AtomicUsize,
    log_reads: AtomicUsize,
    delay_ms: AtomicU64,
    fail_reads: std::sync::atomic::AtomicBool,
    hold_read: std::sync::atomic::AtomicBool,
    read_entered: tokio::sync::Notify,
    read_release: tokio::sync::Notify,
    contexts: std::sync::Mutex<Vec<Value>>,
}
impl OperationHandler for Device {
    fn handle<'a>(
        &'a self,
        _c: RequestContext,
        r: Value,
    ) -> Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            if r["method"] == "manage.read" && !self.fail_reads.load(Ordering::SeqCst) {
                let n = self.reads.fetch_add(1, Ordering::SeqCst);
                self.contexts.lock().unwrap().push(r.clone());
                if self.hold_read.load(Ordering::SeqCst) {
                    self.read_entered.notify_one();
                    self.read_release.notified().await;
                }
                tokio::time::sleep(Duration::from_millis(self.delay_ms.load(Ordering::SeqCst)))
                    .await;
                // A distinct sample per call proves retries never resample.
                return json!({"type":"reply","correlation_id":r["correlation_id"],
                    "result":{"step":1,"snapshot_hash":"ab".repeat(32),
                    "text":format!("sample-{n}"),"next_offset":8,"eof":true}});
            }
            json!({"type":"error","correlation_id":r["correlation_id"],
                "error":{"code":"permission_denied","message":"SECRET-DETAIL","retryable":false,"details":{"x":"SECRET-DETAIL"}}})
        })
    }
    fn handle_manage<'a>(
        &'a self,
        c: RequestContext,
        r: Value,
        mut stream: ManageStream<'a>,
    ) -> Pin<Box<dyn std::future::Future<Output = Result<Value, ManageError>> + Send + 'a>> {
        Box::pin(async move {
            self.tails.fetch_add(1, Ordering::SeqCst);
            self.contexts.lock().unwrap().push(r.clone());
            if self.hold_read.load(Ordering::SeqCst) {
                self.read_entered.notify_one();
                self.read_release.notified().await;
            }
            tokio::time::sleep(Duration::from_millis(self.delay_ms.load(Ordering::SeqCst))).await;
            stream
                .send_tail_log(c.deadline, &|next, limit| {
                    if limit > 0 {
                        self.log_reads.fetch_add(1, Ordering::SeqCst);
                    }
                    let start = (next as usize).min(LOG.len());
                    let end = (start + limit).min(LOG.len());
                    Ok((LOG.len() as u64, LOG[start..end].to_vec()))
                })
                .await
        })
    }
}

async fn call(root: &std::path::Path, request: &Value) -> Value {
    let mut stream = tokio::net::UnixStream::connect(root.join("operator.sock"))
        .await
        .unwrap();
    let bytes = serde_json::to_vec(request).unwrap();
    stream.write_u32(bytes.len() as u32).await.unwrap();
    stream.write_all(&bytes).await.unwrap();
    let len = stream.read_u32().await.unwrap();
    let mut bytes = vec![0; len as usize];
    stream.read_exact(&mut bytes).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}
fn read(id: u8, device: EndpointId, target: &str, path: &str, timeout: u64) -> Value {
    json!({"version":"local-2","operation_id":format!("{id:02x}").repeat(16),"op":"manage.read",
        "timeout_ms":timeout,"params":{"device":device.to_string(),"target":target,
        "read":{"path":path,"offset":0,"limit":65536}}})
}
fn tail(id: u8, device: EndpointId, target: &str, timeout: u64) -> Value {
    json!({"version":"local-2","operation_id":format!("{id:02x}").repeat(16),"op":"manage.tail_log",
        "timeout_ms":timeout,"params":{"device":device.to_string(),"target":target,"tail":{"from_offset":0}}})
}

struct Rig {
    _dir: tempfile::TempDir,
    root: std::path::PathBuf,
    kernel: Kernel,
    service: Arc<Service>,
    device: EndpointId,
    target: String,
    fixture: Arc<Device>,
    clock: Arc<AtomicU64>,
    session: coglet_proto::transport::Session,
    uid: u32,
    _peer: LifecyclePeer,
    _lock: StateLock,
    _router: Endpoint,
    hub: EndpointId,
    _tasks: Vec<tokio::task::JoinHandle<()>>,
}
async fn rig(
    policy: impl FnOnce(&str, EndpointId, u32) -> ObservationPolicy,
    workers: bool,
) -> Rig {
    rig_with_waiter(policy, workers, None).await
}
async fn rig_with_waiter(
    policy: impl FnOnce(&str, EndpointId, u32) -> ObservationPolicy,
    workers: bool,
    gate: Option<Arc<DelayedWaiter>>,
) -> Rig {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("router");
    std::fs::create_dir(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    // SAFETY: geteuid has no arguments or mutable memory.
    let uid = unsafe { libc::geteuid() };
    let key = SecretKey::generate();
    let device_key = SecretKey::generate();
    let coglet_key = SecretKey::generate();
    let target = format!("coglet:{}", coglet_key.public());
    let router = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .secret_key(key)
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let endpoint = LifecyclePeer::bind(device_key).await.unwrap();
    let device = endpoint.id();
    let statement = json!({"purpose":"delegation","hub":router.id().to_string(),"device":device.to_string(),
        "coglet":target,"generation":1,"expires":NOW+10000,"methods":METHODS});
    let sig = coglet_key.sign(&signing::preimage("delegation", &statement).unwrap());
    let proof = json!({"statement":statement,"signer":coglet_key.public().to_string(),"signature":hex::encode(sig.to_bytes())});
    let clock = Arc::new(AtomicU64::new(NOW));
    let time = clock.clone();
    let kernel = Kernel::open(
        &root,
        router.id(),
        Arc::new(move || {
            let n = time.load(Ordering::SeqCst);
            (n != 0).then_some(n)
        }),
    )
    .unwrap();
    kernel.open_window(Duration::from_secs(60)).await.unwrap();
    let grants: Vec<_> = METHODS
        .iter()
        .map(|m| Grant {
            method: (*m).into(),
            target: Some(target.clone()),
            expires: NOW + 10000,
            generation: 1,
        })
        .collect();
    let invite = kernel
        .invite(device, Duration::from_secs(60), grants)
        .await
        .unwrap();
    kernel
        .register(Registration {
            coglet: target.clone(),
            device: device.to_string(),
            grant_generation: 1,
            delegation: proof,
            events: vec![],
            actions: vec![],
        })
        .await
        .unwrap();
    let fixture = Arc::new(Device::default());
    let (peer, device_session, session) =
        LifecyclePeer::connect(endpoint, &router, fixture.clone())
            .await
            .unwrap();
    let mut tasks = vec![];
    let incoming = session.clone();
    let serving = kernel.clone();
    tasks.push(tokio::spawn(async move {
        let _ = incoming.serve(Arc::new(serving)).await;
    }));
    let enrolled = device_session.request(json!({"method":"hub.enroll","target":null,"correlation_id":"aa".repeat(16),"timeout_ms":10000,"params":{"invite":invite,"offer":{"versions":["2.0"]}}})).await.unwrap();
    assert_eq!(enrolled["type"], "reply", "{enrolled}");
    let provisioning = Provisioning {
        uid,
        actor: format!("hub:{}", SecretKey::generate().public()),
        memory_sources: vec![],
        operations: vec![],
        max_window_ms: 0,
        grants: vec![],
    };
    let service = Service::new(kernel.clone(), uid, provisioning)
        .unwrap()
        .with_observation(uid, policy(&target, device, uid))
        .unwrap();
    service.provision_observation().await.unwrap();
    service.attach(session.clone()).unwrap();
    let service = Arc::new(service);
    if workers {
        let s = service.clone();
        tasks.push(tokio::spawn(async move { s.run().await }));
    }
    let lock = StateLock::acquire(&root).unwrap();
    let socket = OperatorSocket::bind_locked(&lock).await.unwrap();
    let s: Arc<dyn server::Handler> = match gate {
        Some(gate) => Arc::new(HeldHandler {
            service: service.clone(),
            gate,
        }),
        None => service.clone(),
    };
    tasks.push(tokio::spawn(async move {
        let _ = server::serve(socket, s, 8, std::future::pending()).await;
    }));
    std::mem::forget(device_session);
    Rig {
        _dir: dir,
        root,
        kernel,
        service,
        device,
        target,
        fixture,
        clock,
        session,
        uid,
        _peer: peer,
        _lock: lock,
        hub: router.id(),
        _router: router,
        _tasks: tasks,
    }
}
fn std_policy(target: &str, device: EndpointId, uid: u32) -> ObservationPolicy {
    ObservationPolicy {
        uid,
        actor: format!("coglet:{}", "33".repeat(32)),
        quota_bytes: 16 * 1024 * 1024,
        max_workers: 16,
        mappings: vec![ObservationMapping {
            device: device.to_string(),
            target: target.into(),
            read_paths: vec!["/logs/a.jsonl".into()],
            tail: true,
            max_expires_unix_s: NOW + 5000,
        }],
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_service_read_and_tail_original_observation() {
    let r = rig(std_policy, true).await;
    let read1 = read(1, r.device, &r.target, "/logs/a.jsonl", 5000);
    let first = call(&r.root, &read1).await;
    assert_eq!(first["receipt"]["state"], "applied", "{first}");
    assert_eq!(first["version"], "local-2");
    assert_eq!(first["result"]["text"], "sample-0");
    // Retry (even with a different wait budget) is the ORIGINAL observation.
    let mut again = read1.clone();
    again["timeout_ms"] = json!(7000);
    let second = call(&r.root, &again).await;
    assert_eq!(second["result"]["text"], "sample-0", "{second}");
    assert_eq!(r.fixture.reads.load(Ordering::SeqCst), 1, "no resample");
    // Downstream context is the ORIGINAL mapped actor, never a caller actor.
    let sent = r.fixture.contexts.lock().unwrap()[0].clone();
    assert_eq!(
        sent["context"],
        json!({"actor":format!("coglet:{}", "33".repeat(32))})
    );
    // A fresh ID is a fresh sample.
    let third = call(
        &r.root,
        &read(2, r.device, &r.target, "/logs/a.jsonl", 5000),
    )
    .await;
    assert_eq!(third["result"]["text"], "sample-1");
    // Tail: exact bytes/cursor from the real encrypted stream.
    let t = call(&r.root, &tail(3, r.device, &r.target, 2000)).await;
    assert_eq!(t["receipt"]["state"], "applied", "{t}");
    assert_eq!(t["result"], json!({"hex":hex::encode(LOG),"next_offset":6}));
    // A changed intent with the same ID conflicts.
    let mut changed = read1.clone();
    changed["params"]["read"]["offset"] = json!(1);
    assert_eq!(call(&r.root, &changed).await["error"]["code"], "conflict");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_service_exact_scope_and_unmapped_denials() {
    let r = rig(std_policy, true).await;
    let denied = |v: Value| {
        assert_eq!(v["receipt"], Value::Null, "{v}");
        assert_eq!(v["error"]["code"], "permission_denied", "{v}");
        assert_eq!(v["result"], Value::Null);
    };
    // Unlisted path, foreign target, foreign device: identical common denial.
    denied(
        call(
            &r.root,
            &read(4, r.device, &r.target, "/logs/other.jsonl", 1000),
        )
        .await,
    );
    denied(
        call(
            &r.root,
            &read(
                5,
                r.device,
                &format!("coglet:{}", "99".repeat(32)),
                "/logs/a.jsonl",
                1000,
            ),
        )
        .await,
    );
    denied(
        call(
            &r.root,
            &read(
                6,
                SecretKey::generate().public(),
                &r.target,
                "/logs/a.jsonl",
                1000,
            ),
        )
        .await,
    );
    // Nothing reached the device and none of those IDs was consumed.
    assert_eq!(r.fixture.reads.load(Ordering::SeqCst), 0);
    let ok = call(
        &r.root,
        &read(4, r.device, &r.target, "/logs/a.jsonl", 5000),
    )
    .await;
    assert_eq!(
        ok["receipt"]["state"], "applied",
        "ID not consumed by denial: {ok}"
    );
    // Read authority does not imply tail.
    let r2 = rig(
        |t, d, u| {
            let mut p = std_policy(t, d, u);
            p.mappings[0].tail = false;
            p
        },
        true,
    )
    .await;
    denied(call(&r2.root, &tail(7, r2.device, &r2.target, 1000)).await);
    assert_eq!(r2.fixture.tails.load(Ordering::SeqCst), 0);
    // Wrong service UID is never admitted.
    use coglet_hub::operator::{
        PeerIdentity, Request,
        server::{Handler, Reply},
    };
    let req = Request::parse(
        &serde_json::to_vec(&read(8, r.device, &r.target, "/logs/a.jsonl", 1000)).unwrap(),
    )
    .unwrap();
    let reply = r
        .service
        .admit(
            PeerIdentity {
                uid: r.uid + 1,
                gid: None,
                pid: None,
            },
            req,
        )
        .await
        .unwrap();
    assert!(matches!(reply, Reply::Rejected(v) if v["error"]["code"] == "permission_denied"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_service_revocation_fails_closed_without_cached_bytes() {
    let r = rig(std_policy, true).await;
    let req = read(9, r.device, &r.target, "/logs/a.jsonl", 5000);
    let first = call(&r.root, &req).await;
    assert_eq!(first["result"]["text"], "sample-0", "{first}");
    r.kernel.revoke_peer(r.device).await.unwrap();
    let retry = call(&r.root, &req).await;
    assert_eq!(retry["error"]["code"], "permission_denied", "{retry}");
    assert_eq!(retry["result"], Value::Null);
    assert!(!retry.to_string().contains("sample-0"));
    // Purged: re-enrollment/new grant never resurrects the old ID's bytes.
    assert_eq!(call(&r.root, &req).await["result"], Value::Null);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_service_deadline_includes_queue_time_and_never_extends() {
    let r = rig(std_policy, true).await;
    r.fixture.delay_ms.store(2000, Ordering::SeqCst);
    let req = read(10, r.device, &r.target, "/logs/a.jsonl", 300);
    let first = call(&r.root, &req).await;
    // The socket waiter and worker share the original deadline. The worker may
    // commit expiry before the waiter discloses: both observations are valid.
    // Requiring queued here races two correct deadline paths under CI load.
    assert!(
        matches!(
            first["receipt"]["state"].as_str(),
            Some("queued" | "failed")
        ),
        "{first}"
    );
    let mut retry = req.clone();
    retry["timeout_ms"] = json!(30000); // waits longer, never extends the worker
    let done = call(&r.root, &retry).await;
    assert_eq!(done["receipt"]["state"], "failed", "{done}");
    assert_eq!(done["error"]["code"], "deadline_exceeded");
    assert_eq!(done["result"], Value::Null);
    assert!(!done.to_string().contains("SECRET"));
    if first["receipt"]["state"] == "failed" {
        assert_eq!(first, done, "already terminal expiry is immutable");
    }
    assert_eq!(
        call(&r.root, &retry).await,
        done,
        "same original terminal on another socket"
    );
    assert!(
        r.fixture.reads.load(Ordering::SeqCst) <= 1,
        "a longer waiter must never resample"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_service_caps_release_and_refused_id_stays_unconsumed() {
    let r = rig(
        |t, d, u| {
            let mut p = std_policy(t, d, u);
            p.max_workers = 1;
            p
        },
        true,
    )
    .await;
    r.fixture.delay_ms.store(1500, Ordering::SeqCst);
    let first = {
        let (root, device, target) = (r.root.clone(), r.device, r.target.clone());
        tokio::spawn(async move {
            call(&root, &read(11, device, &target, "/logs/a.jsonl", 20000)).await
        })
    };
    tokio::time::sleep(Duration::from_millis(400)).await;
    // Aggregate/per-peer cap: pre-admission resource_exhausted, ID not consumed.
    let refused = call(
        &r.root,
        &read(12, r.device, &r.target, "/logs/a.jsonl", 100),
    )
    .await;
    assert_eq!(refused["error"]["code"], "resource_exhausted", "{refused}");
    assert_eq!(refused["receipt"], Value::Null);
    let finished = first.await.unwrap();
    assert_eq!(finished["receipt"]["state"], "applied", "{finished}");
    r.fixture.delay_ms.store(0, Ordering::SeqCst);
    let reused = call(
        &r.root,
        &read(12, r.device, &r.target, "/logs/a.jsonl", 5000),
    )
    .await;
    assert_eq!(
        reused["receipt"]["state"], "applied",
        "refused ID stays unconsumed: {reused}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_service_restart_terminalizes_unfinished_unavailable() {
    let r = rig(std_policy, true).await;
    r.fixture.delay_ms.store(3000, Ordering::SeqCst);
    let req = read(13, r.device, &r.target, "/logs/a.jsonl", 10000);
    // Observe actual committed admission immediately, without spending the
    // original worker deadline waiting for the socket caller's timeout. The old
    // test raced its 100ms expiry against opening the second Kernel.
    let original = r
        .service
        .admit(
            coglet_hub::operator::PeerIdentity {
                uid: r.uid,
                gid: None,
                pid: None,
            },
            parsed(&req),
        )
        .await
        .unwrap();
    assert!(
        matches!(original, coglet_hub::operator::server::Reply::Observation { ref ready, .. }
        if !*ready.borrow())
    );
    let db = rusqlite::Connection::open(r.root.join("kernel.db")).unwrap();
    let stored: String = db
        .query_row("SELECT response FROM operator_operations", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&stored).unwrap()["receipt"]["state"],
        "queued"
    );
    // Same durable store, new process epoch (no provable monotonic deadline).
    let kernel2 = Kernel::open(&r.root, r.hub, Arc::new(|| Some(NOW))).unwrap();
    let provisioning = Provisioning {
        uid: r.uid,
        actor: format!("hub:{}", SecretKey::generate().public()),
        memory_sources: vec![],
        operations: vec![],
        max_window_ms: 0,
        grants: vec![],
    };
    let restarted = Service::new(kernel2, r.uid, provisioning)
        .unwrap()
        .with_observation(r.uid, std_policy(&r.target, r.device, r.uid))
        .unwrap();
    let restarted = Arc::new(restarted);
    let s = restarted.clone();
    let task = tokio::spawn(async move { s.run().await });
    tokio::time::sleep(Duration::from_millis(500)).await;
    use coglet_hub::operator::{PeerIdentity, Request, server::Handler};
    let mut retry = req.clone();
    retry["timeout_ms"] = json!(1000);
    let parsed = Request::parse(&serde_json::to_vec(&retry).unwrap()).unwrap();
    let reply = restarted
        .admit(
            PeerIdentity {
                uid: r.uid,
                gid: None,
                pid: None,
            },
            parsed,
        )
        .await
        .unwrap();
    let v = reply
        .response(tokio::time::Instant::now() + Duration::from_secs(1))
        .await
        .unwrap();
    assert_eq!(v["receipt"]["state"], "failed", "{v}");
    assert_eq!(v["error"]["code"], "unavailable");
    assert_eq!(v["result"], Value::Null);
    task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_attach_service_downstream_error_is_sanitized_and_releases_slot() {
    let r = rig(std_policy, true).await;
    r.fixture.fail_reads.store(true, Ordering::SeqCst);
    let failed = call(
        &r.root,
        &read(14, r.device, &r.target, "/logs/a.jsonl", 5000),
    )
    .await;
    assert_eq!(failed["receipt"]["state"], "failed", "{failed}");
    assert_eq!(failed["error"]["code"], "permission_denied");
    assert_eq!(failed["error"]["details"], json!({}));
    assert!(!failed.to_string().contains("SECRET"), "{failed}");
    // Original failure is retained; the slot was released for a new ID.
    r.fixture.fail_reads.store(false, Ordering::SeqCst);
    let retry = call(
        &r.root,
        &read(14, r.device, &r.target, "/logs/a.jsonl", 5000),
    )
    .await;
    assert_eq!(retry["receipt"]["state"], "failed");
    let fresh = call(
        &r.root,
        &read(15, r.device, &r.target, "/logs/a.jsonl", 5000),
    )
    .await;
    assert_eq!(fresh["receipt"]["state"], "applied", "{fresh}");
}
