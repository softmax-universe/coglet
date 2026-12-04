//! Real cogletd emergency consumer seam. Called only by the explicit native
//! operator-saga proof. This qualifies socket consumption and original-stop
//! custody, not a promotion supervisor, failed-guest rollback or output effects.
use coglet_hub::kernel::promotion::local_emergency::{
    EmergencyBinding, EmergencyClient, RevokeDurability, RevokedLease, StopReconciliation,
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
    json!({"socket":socket,"principals":[{"principal":"m3-consumer","uid":uid,
        "actor":actor,"target":target,"ticket":null,
        "stop":{"actor":actor,"ticket":null,"operation_id":stop_id(),"params":{}}}]})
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

async fn raw(socket: &Path, actor: &str, target: &str, method: &str, params: Value) -> Value {
    let frame = json!({"version":1,"method":method,"nonce":format!("native-{method}"),
        "principal":"m3-consumer","actor":actor,"target":target,"ticket":null,"params":params});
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
    if method == "attest_applied" {
        eprintln!(
            "native attest_applied frame bytes (excluding newline): {}",
            line.len().saturating_sub(1)
        );
    }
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
    commit: &Value,
    wasm: &str,
    session: &Session,
    daemon_pid: u32,
    expected_patch: &Value,
    children: &Value,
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
    let pins = json!({"generation":1,"commit":commit,"executable_sha256":wasm});
    // Real builder-produced admission, not a synthetic small patch. The frozen
    // reply bound still applies to BOTH copies of the original signed admission.
    let attested = raw(socket, actor, target, "attest_applied", pins.clone()).await;
    assert_eq!(attested["ok"], true, "native applied attestation refused");
    let applied = &attested["result"];
    assert_eq!(applied["generation"], pins["generation"]);
    assert_eq!(applied["commit"], pins["commit"]);
    assert_eq!(applied["executable_sha256"], pins["executable_sha256"]);
    assert_eq!(applied["code"]["patch"], *expected_patch);
    assert_eq!(applied["initial"]["code"], applied["code"]);
    for (scope, child) in [
        (&applied["code"]["scope"], &children[1]),
        (&applied["initial"]["install"]["scope"], &children[2]),
    ] {
        let mut expected = json!({"actor":child["context"]["actor"], "method":child["method"]});
        if let Some(ticket) = child["context"].get("ticket") {
            expected["ticket"] = ticket.clone();
        }
        assert_eq!(
            *scope, expected,
            "exact original receipt scope, including ticket absence"
        );
    }
    assert_eq!(
        applied["code"]["operation_id"],
        children[1]["correlation_id"]
    );
    assert_eq!(
        applied["initial"]["install"]["operation_id"],
        children[2]["correlation_id"]
    );
    assert_eq!(applied["boundary"]["kind"], "install");
    assert_eq!(applied["receipt"]["state"], "applied");
    assert_eq!(
        applied["receipt"]["operation_id"],
        children[2]["correlation_id"]
    );
    // An idle native start must establish its durable clock before any adapter
    // traffic. Neither probe qualifies a promotion/probation supervisor.
    let health = raw(socket, actor, target, "observe_health", pins.clone()).await;
    assert_eq!(health["ok"], true, "idle native health: {health}");
    let sample = &health["result"];
    assert_eq!(sample["generation"], pins["generation"]);
    assert_eq!(sample["commit"], pins["commit"]);
    assert_eq!(sample["executable_sha256"], pins["executable_sha256"]);
    assert_eq!(sample["lifecycle"], "running");
    assert_eq!(
        sample["counters"],
        json!({"attempted":0,"committed":0,"failed":0,"budget_exceeded":0})
    );
    assert_eq!(sample["attempt_fence"], "clear");
    assert_eq!(sample["output_lease_state"], "closed");
    assert!(sample["clock"]["continuous_millis"].as_u64().is_some());
    assert!(sample["clock"]["logical_millis"].as_u64().is_some());
    assert_eq!(
        sample["clock"]["runtime_anchor"].as_str().unwrap().len(),
        64
    );
    let next = raw(socket, actor, target, "observe_health", pins.clone()).await;
    assert_eq!(next["ok"], true, "second idle native health: {next}");
    assert!(
        next["result"]["observation_sequence"].as_u64().unwrap()
            > sample["observation_sequence"].as_u64().unwrap()
    );
    assert_eq!(
        next["result"]["clock"]["runtime_anchor"],
        sample["clock"]["runtime_anchor"]
    );
    // Any prior authenticated reply supplies this per-process identity. This
    // lease control remains separate from exact applied-generation consumption
    // and durable promotion/probation reconciliation.
    let identity = raw(socket, actor, target, "reconcile_emergency_stop", json!({})).await;
    assert_eq!(identity["ok"], true, "{identity}");
    assert_eq!(identity["result"], json!({"state":"none"}));
    let mut enable = pins.clone();
    enable["daemon_instance"] = identity["daemon_instance"].clone();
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
    assert_eq!(
        fenced.daemon_instance(),
        identity["daemon_instance"].as_str().unwrap()
    );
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
