//! Real cogletd emergency consumer seam. Called only by the explicit native
//! operator-saga proof. This qualifies socket consumption and original-stop
//! custody, not a promotion supervisor, failed-guest rollback or output effects.
use coglet_hub::kernel::promotion::local_applied::AppliedAttestation;
use coglet_hub::kernel::promotion::local_emergency::{
    EmergencyBinding, EmergencyClient, RevokeDurability, RevokedLease, StopReconciliation,
};
use coglet_hub::kernel::promotion::local_health::{
    ActivationKind, AttemptFence, HealthClient, HealthCounters, Lifecycle, OutputLeaseState,
};
use coglet_proto::transport::Session;
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
};

fn stop_id() -> String {
    "ef".repeat(16)
}
pub fn profile(socket: &Path, uid: u32, actor: &str, target: &str) -> Value {
    profile_with_stop(socket, uid, actor, target, &stop_id())
}
pub fn profile_with_stop(socket: &Path, uid: u32, actor: &str, target: &str, stop: &str) -> Value {
    json!({"socket":socket,"principals":[{"principal":"m3-consumer","uid":uid,
        "actor":actor,"target":target,"ticket":null,
        "stop":{"actor":actor,"ticket":null,"operation_id":stop,"params":{}}}]})
}
pub fn binding(socket: &Path, uid: u32, actor: &str, target: &str) -> EmergencyBinding {
    EmergencyBinding {
        socket: socket.to_owned(),
        producer_uid: uid,
        principal: "m3-consumer".into(),
        actor: actor.into(),
        target: target.into(),
        ticket: None,
        stop_operation_id: stop_id(),
    }
}
fn complete_reply(line: &str) -> bool {
    // Match the producer write path: body <65536, then one newline.
    line.ends_with('\n') && line.len() <= 65536
}

#[test]
fn native_reply_frame_bound_includes_newline() {
    assert!(complete_reply(&("x".repeat(65535) + "\n")));
    assert!(!complete_reply(&("x".repeat(65536) + "\n")));
    assert!(!complete_reply(&"x".repeat(65536)));
    assert!(!complete_reply(""));
}

pub(super) async fn raw(
    socket: &Path,
    actor: &str,
    target: &str,
    method: &str,
    params: Value,
) -> Value {
    raw_principal(socket, actor, target, "m3-consumer", method, params).await
}
pub(super) async fn raw_principal(
    socket: &Path,
    actor: &str,
    target: &str,
    principal: &str,
    method: &str,
    params: Value,
) -> Value {
    raw_scoped(socket, actor, target, principal, None, method, params).await
}
pub(super) async fn raw_scoped(
    socket: &Path,
    actor: &str,
    target: &str,
    principal: &str,
    ticket: Option<&str>,
    method: &str,
    params: Value,
) -> Value {
    let frame = json!({"version":1,"method":method,"nonce":format!("native-{method}"),
        "principal":principal,"actor":actor,"target":target,"ticket":ticket,"params":params});
    let mut s = UnixStream::connect(socket).await.unwrap();
    let mut bytes = serde_json::to_vec(&frame).unwrap();
    bytes.push(b'\n');
    s.write_all(&bytes).await.unwrap();
    let mut line = String::new();
    tokio::time::timeout(
        Duration::from_secs(8),
        BufReader::new(s.take(65538)).read_line(&mut line),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        complete_reply(&line),
        "native {method} reply exceeds frozen frame bound or is incomplete"
    );
    serde_json::from_str(&line)
        .unwrap_or_else(|error| panic!("native {method} reply invalid: {error}; raw: {line:?}"))
}

#[cfg(target_os = "linux")]
fn ordinary_workers(pid: u32) -> usize {
    std::fs::read_dir(format!("/proc/{pid}/task"))
        .unwrap()
        .filter_map(|t| std::fs::read_to_string(t.ok()?.path().join("comm")).ok())
        .filter(|name| name.trim_end() == &"cogletd-producer"[..15])
        .count()
}

pub async fn fence_running(
    binding: EmergencyBinding,
    attestation: &AppliedAttestation,
    session: &Session,
    daemon_pid: u32,
) {
    let c = EmergencyClient::new(binding.clone()).unwrap();
    let (socket, actor, target) = (
        &binding.socket,
        binding.actor.as_str(),
        binding.target.as_str(),
    );
    assert_eq!(
        c.reconcile_stop().await.unwrap(),
        StopReconciliation::None,
        "no armed obligation is not a stopped claim"
    );
    // Idle native start establishes a durable clock before adapter traffic.
    let mut health = HealthClient::new(attestation);
    let first = health.observe().await.unwrap();
    let next = health.observe().await.unwrap();
    let applied = attestation.result();
    let idle = HealthCounters {
        attempted: 0,
        committed: 0,
        failed: 0,
        budget_exceeded: 0,
    };
    for observation in [&first, &next] {
        assert_eq!(observation.daemon_instance(), attestation.daemon_instance());
        let sample = observation.result();
        assert_eq!(sample.generation, applied["generation"].as_u64().unwrap());
        assert_eq!(sample.commit, applied["commit"].as_str().unwrap());
        assert_eq!(
            sample.executable_sha256,
            applied["executable_sha256"].as_str().unwrap()
        );
        assert_eq!(
            sample.applied_operation_id,
            applied["code"]["operation_id"].as_str().unwrap()
        );
        assert_eq!(sample.activation().kind, ActivationKind::Install);
        assert_eq!(
            sample.activation().operation_id,
            applied["boundary"]["operation_id"].as_str().unwrap()
        );
        assert_eq!(sample.activation().step, Some(0));
        assert_eq!(sample.activation().trace_id, None);
        assert_eq!(sample.lifecycle, Lifecycle::Running);
        assert_eq!(*sample.counters(), idle);
        assert_eq!(sample.attempt_fence, AttemptFence::Clear);
        assert_eq!(sample.output_lease_state, OutputLeaseState::Closed);
    }
    let oldest = first.result();
    let newest = next.result();
    assert!(newest.observation_sequence > oldest.observation_sequence);
    assert_eq!(newest.producer_instance, oldest.producer_instance);
    assert_eq!(newest.clock().runtime_anchor, oldest.clock().runtime_anchor);
    assert!(newest.clock().continuous_millis >= oldest.clock().continuous_millis);
    assert!(newest.clock().logical_millis >= oldest.clock().logical_millis);
    let enable = json!({"generation":newest.generation,"commit":newest.commit,
        "executable_sha256":newest.executable_sha256,"daemon_instance":next.daemon_instance()});
    let enabled = raw(socket, actor, target, "enable_output_lease", enable).await;
    assert_eq!(enabled["ok"], true, "{enabled}");
    assert_eq!(enabled["result"]["lease"], "enabled");

    // Hold all 16 ordinary workers with incomplete frames. Observe kernel
    // process thread state before relying on saturation, never a blind sleep.
    #[cfg(target_os = "linux")]
    let held = {
        let threads = || ordinary_workers(daemon_pid);
        tokio::time::timeout(Duration::from_secs(3), async {
            while threads() != 1 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("ordinary workers idle");
        let mut held = Vec::new();
        for _ in 0..16 {
            held.push(UnixStream::connect(socket).await.unwrap());
        }
        tokio::time::timeout(Duration::from_secs(2), async {
            while threads() != 17 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("all ordinary producer workers occupied");
        held
    };
    #[cfg(not(target_os = "linux"))]
    let _ = daemon_pid;
    let fenced = c.revoke().await.unwrap();
    assert_eq!(fenced.lease(), RevokedLease::Revoked);
    assert!(fenced.in_flight_drained());
    assert_eq!(fenced.durability(), RevokeDurability::Recorded);
    assert_eq!(fenced.daemon_instance(), next.daemon_instance());
    #[cfg(target_os = "linux")]
    {
        drop(held);
        tokio::time::timeout(Duration::from_secs(3), async {
            while ordinary_workers(daemon_pid) != 1 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("ordinary workers retired after releasing saturation");
    }
    // Gate closure alone leaves the runtime running; only reconciliation stops.
    // Frozen status is a lifecycle cross-check only, NOT health qualification
    // or generation/executable attestation. This idle guest has no adapter step.
    let status = session
        .request(json!({"method":"hub.status","target":target,
        "correlation_id":"ec".repeat(16),"timeout_ms":10000,"context":{"actor":actor},
        "params":{}}))
        .await
        .unwrap();
    assert_eq!(status["result"]["state"], "running", "{status}");
    assert_eq!(
        c.reconcile_stop().await.unwrap(),
        StopReconciliation::Stopped {
            operation_id: stop_id()
        }
    );
    let receipt = session
        .request(json!({"method":"hub.receipt","target":target,
        "correlation_id":"ed".repeat(16),"timeout_ms":10000,"context":{"actor":actor},
        "params":{"operation_id":stop_id()}}))
        .await
        .unwrap();
    assert_eq!(receipt["result"]["operation_id"], stop_id(), "{receipt}");
    assert_eq!(receipt["result"]["state"], "applied", "{receipt}");
}
pub async fn after_restart(socket: &Path, uid: u32, actor: &str, target: &str) {
    let c = EmergencyClient::new(binding(socket, uid, actor, target)).unwrap();
    assert_eq!(
        c.reconcile_stop().await.unwrap(),
        StopReconciliation::Stopped {
            operation_id: stop_id()
        },
        "fresh consumer recovers producer-retained original emergency stop after SIGKILL"
    );
    let fence = c.revoke().await.unwrap();
    assert_eq!(fence.durability(), RevokeDurability::NotRequired);
}
