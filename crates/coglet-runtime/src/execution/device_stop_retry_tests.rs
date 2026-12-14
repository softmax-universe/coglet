//! Stop retry-loop component proof with the real WAL handoff. Full authenticated
//! daemon/SQL and native outcome coverage remains in policy_producers.
use super::*;
use crate::device::stop_until_terminal;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn service(path: &Path) -> Arc<Mutex<RuntimeService>> {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|path, _| !path.starts_with("/data/"));
    let mut service = RuntimeService::open(path, &setup, 16).unwrap();
    service
        .managed_install(&json!({"live_commit":"a".repeat(40)}), &"f".repeat(32))
        .unwrap();
    Arc::new(Mutex::new(service))
}

fn stop(service: &Mutex<RuntimeService>) -> Result<Value> {
    service.lock().unwrap().managed_operation(
        &"1".repeat(32),
        &"2".repeat(64),
        false,
        0,
        &ReceiptScope {
            actor: "operator".into(),
            ticket: None,
            method: "hub.stop".into(),
        },
    )
}

#[tokio::test]
async fn stop_retries_real_writer_handoff_without_publishing_stale_state() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stop.wal");
    let service = service(&path);
    let writer = service.lock().unwrap().store.detach_writer().unwrap();
    let before = serde_json::to_value(&service.lock().unwrap().state).unwrap();
    let (attempted, mut attempts) = tokio::sync::mpsc::unbounded_channel();
    let pending = service.clone();
    let task = tokio::spawn(async move {
        stop_until_terminal(tokio::time::Instant::now() + Duration::from_secs(3), || {
            let result = stop(&pending);
            attempted.send(result.clone()).unwrap();
            std::future::ready(result)
        })
        .await
    });
    let first = tokio::time::timeout(Duration::from_secs(1), attempts.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.unwrap_err(), "WAL commit in progress");
    assert!(
        !task.is_finished(),
        "writer contention must not terminate stop"
    );
    {
        // An observed refusal, not a sleep, establishes the writer-away race.
        let mut locked = service.try_lock().unwrap();
        assert_eq!(serde_json::to_value(&locked.state).unwrap(), before);
        assert!(
            locked
                .managed_operation_receipt(&"1".repeat(32), &"2".repeat(64))
                .unwrap()
                .is_none()
        );
        locked.store = writer;
    }
    let receipt = task.await.unwrap().unwrap();
    assert_eq!(receipt["state"], "applied");
    assert_eq!(
        stop(&service).unwrap(),
        receipt,
        "same original ID is idempotent"
    );
    drop(service);
    let store = DurableStore::open_completed(&path).unwrap();
    assert_eq!(
        store.state().unwrap()["managed"]["operations"]["1".repeat(32)]["receipt"],
        receipt
    );
}

#[tokio::test]
async fn stop_writer_retry_preserves_original_deadline_and_fresh_authority_errors() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(&dir.path().join("deadline.wal"));
    let writer = service.lock().unwrap().store.detach_writer().unwrap();
    let before = serde_json::to_value(&service.lock().unwrap().state).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(30);
    let mut calls = 0;
    let expired = stop_until_terminal(deadline, || {
        calls += 1;
        assert!(tokio::time::Instant::now() < deadline);
        std::future::ready(stop(&service))
    })
    .await;
    assert_eq!(expired.unwrap_err(), "unavailable");
    assert!(calls > 0);
    // The next attempt must propagate newly observed authority refusal, rather
    // than carrying a previous proof or classifying all unavailable as busy.
    let mut calls = 0;
    let denied = stop_until_terminal(tokio::time::Instant::now() + Duration::from_secs(3), || {
        calls += 1;
        std::future::ready(if calls == 1 {
            stop(&service)
        } else {
            Err("permission_denied".into())
        })
    })
    .await;
    assert_eq!(denied.unwrap_err(), "permission_denied");
    assert_eq!(calls, 2);
    for error in ["WAL requires recovery", "unavailable", "conflict"] {
        let mut calls = 0;
        let failed =
            stop_until_terminal(tokio::time::Instant::now() + Duration::from_secs(3), || {
                calls += 1;
                std::future::ready(Err(error.to_owned()))
            })
            .await;
        assert_eq!(failed.unwrap_err(), error);
        assert_eq!(calls, 1);
    }
    let mut locked = service.lock().unwrap();
    assert_eq!(serde_json::to_value(&locked.state).unwrap(), before);
    locked.store = writer;
    assert!(
        locked
            .managed_operation_receipt(&"1".repeat(32), &"2".repeat(64))
            .unwrap()
            .is_none(),
        "no delayed stop may appear after expiry or authority refusal"
    );
}
