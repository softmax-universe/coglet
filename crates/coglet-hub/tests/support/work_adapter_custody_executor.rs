//! Executor adapter ledger over genuine peering custody, not a runtime/model proof.
use super::*;
use coglet_hub::work_router::{AdapterEpoch, AdapterNow};
const SURFACE: &str = "surface:abababababababababababababababababababababababababababababababab";

#[tokio::test]
async fn installed_executor_epoch_is_fenced_by_independent_store_pin() {
    let env = Env::new().await;
    let req = to_assigned(&env, "7c", 1_000_000).await;
    let rid = req["request"].as_str().unwrap();
    let mut pin = AdapterEpoch {
        surface: SURFACE.into(),
        role: WorkRole::Executor,
        coglet: env.exec.clone(),
        grant_epoch: 1,
        expires_us: 10_000_000,
        witness: WitnessPin::of(&env.b.witness),
    };
    env.b().work_adapter_pin_epoch(&pin).unwrap();
    let now = AdapterNow {
        adapter_us: Some(1000),
        work: NOW,
    };
    assert!(
        env.b()
            .work_adapter_assign_for(&pin, &env.b.witness, rid, true, &now)
            .is_ok()
    );
    let old = pin.clone();
    pin.grant_epoch = 2;
    Store::open(&env.b.path)
        .unwrap()
        .work_adapter_pin_epoch(&pin)
        .unwrap();
    let before = env.b().audit().unwrap();
    assert!(matches!(
        env.b()
            .work_adapter_assign_for(&old, &env.b.witness, rid, true, &now),
        Err(Error::Denied)
    ));
    assert_eq!(env.b().audit().unwrap(), before);
    assert!(
        env.b()
            .work_adapter_assign_for(&pin, &env.b.witness, rid, true, &now)
            .is_ok()
    );
    env.close().await;
}

#[tokio::test]
async fn executor_adapter_complete_is_atomic_progress_terminal_and_original_retry() {
    let env = Env::new().await;
    let req = to_assigned(&env, "6b", 1_000_000).await;
    let rid = req["request"].as_str().unwrap();
    env.b()
        .work_adapter_pin_epoch(&AdapterEpoch {
            surface: SURFACE.into(),
            role: WorkRole::Executor,
            coglet: env.exec.clone(),
            grant_epoch: 1,
            expires_us: 10_000_000,
            witness: WitnessPin::of(&env.b.witness),
        })
        .unwrap();
    let now = AdapterNow {
        adapter_us: Some(1000),
        work: NOW,
    };
    let act = |id: &str, report: Value| {
        json!({"grant_epoch":1,"action":{
        "coglet":env.exec,"id":id.repeat(16),"capability":"intent.complete",
        "args":report,"deadline":500_000,"correlation_id":"94".repeat(16)}})
    };
    let progress = act("91", env.complete(&req, "working"));
    let out = env
        .b()
        .work_adapter_act(SURFACE, &env.b.witness, &progress, &now)
        .unwrap();
    assert!(out.accepted);
    assert_eq!(out.state.as_deref(), Some("working"));
    assert_eq!(
        env.b()
            .work_router_state(WorkRole::Executor, rid)
            .unwrap()
            .as_deref(),
        Some("assigned")
    );
    let done = act("92", env.complete(&req, "succeeded"));
    let raw = rusqlite::Connection::open(&env.b.path).unwrap();
    // A failed FINAL adapter audit must roll back the previously written terminal.
    raw.execute_batch("CREATE TRIGGER fail_complete_receipt BEFORE INSERT ON audit WHEN NEW.record LIKE '%work_adapter.act%' BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
    assert!(matches!(
        env.b()
            .work_adapter_act(SURFACE, &env.b.witness, &done, &now),
        Err(Error::Storage(_))
    ));
    let other = Store::open(&env.b.path).unwrap();
    assert!(
        other
            .work_adapter_action(&env.exec, &"92".repeat(16))
            .unwrap()
            .is_none()
    );
    assert_eq!(
        other
            .work_router_state(WorkRole::Executor, rid)
            .unwrap()
            .as_deref(),
        Some("assigned")
    );
    drop(other);
    raw.execute_batch("DROP TRIGGER fail_complete_receipt")
        .unwrap();
    let first = env
        .b()
        .work_adapter_act(SURFACE, &env.b.witness, &done, &now)
        .unwrap();
    assert!(first.accepted && !first.replayed);
    assert_eq!(first.state.as_deref(), Some("terminal"));
    let audit = env.b().audit().unwrap();
    *env.b.store.lock().unwrap() = Store::open(&env.b.path).unwrap();
    env.b.authority.revoke_peer(env.b.witness.hub).unwrap();
    // Retained admission metadata only: no renewed execution or disclosure authority.
    let late = AdapterNow {
        adapter_us: Some(20_000_000),
        work: at(20_000_000),
    };
    let replay = env
        .b()
        .work_adapter_act(SURFACE, &env.b.witness, &done, &late)
        .unwrap();
    assert!(replay.accepted && replay.replayed && replay.state.is_none());
    assert_eq!(replay.receipt, first.receipt);
    assert_eq!(env.b().audit().unwrap(), audit);
    let mut changed = done.clone();
    changed["action"]["args"]["summary"] = json!("different");
    assert!(matches!(
        env.b()
            .work_adapter_act(SURFACE, &env.b.witness, &changed, &late),
        Err(Error::Conflict(_))
    ));
    env.close().await;
}
