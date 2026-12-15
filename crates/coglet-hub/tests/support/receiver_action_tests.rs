//! Receiver action-deadline retention over the shared encrypted lifecycle fixture.
use super::*;
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn receiver_action_expired_is_retained_without_dispatch_or_outcome() {
    let mut env = receiver_env(212).await;
    let action = json!({"id":"12".repeat(16),"coglet":env.coglet,"capability":"test.move","args":{},"deadline":0,"correlation_id":"13".repeat(16)});
    let request = env.request("hub.actions", json!({"action":action}));
    let result = env.call(request.clone()).await;
    assert_eq!(result["result"]["accepted"], false, "{result}");
    assert_eq!(result["result"]["error"]["code"], "deadline_exceeded");
    env.restart_handler().await;
    assert_eq!(env.call(request.clone()).await, result);
    let mut changed = request;
    changed["params"]["action"]["args"] = json!({"different":true});
    assert_eq!(env.call(changed).await["error"]["code"], "conflict");
    let service = env
        .handler
        .as_ref()
        .unwrap()
        .share_service(&env.coglet)
        .unwrap();
    {
        let locked = service.lock().unwrap();
        assert_eq!(locked.queued(), 0);
        assert!(locked.records().is_empty());
    }
    drop(service);
    env.serve.abort();
    let _ = (&mut env.serve).await;
    drop(env.handler.take());
    let wal = env
        .config
        .wal_root
        .join(coglet_runtime::digest(env.coglet.as_bytes()))
        .join("state.wal");
    let store = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match coglet_runtime::DurableStore::open(&wal) {
                Ok(store) => break store,
                Err(e) if e.starts_with("WAL already owned:") => tokio::task::yield_now().await,
                Err(e) => panic!("{e}"),
            }
        }
    })
    .await
    .unwrap();
    let state = store.state().unwrap();
    assert!(
        state["dispatches"].as_object().unwrap().is_empty(),
        "receiver rejection never prepared adapter bytes"
    );
    assert!(state["dispatch_order"].as_array().unwrap().is_empty());
    assert_eq!(
        state["receiver"]["rejected_actions"]
            .as_object()
            .unwrap()
            .len(),
        1
    );
    assert!(store.records().is_empty());
}
