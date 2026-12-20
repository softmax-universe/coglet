use super::*;

#[tokio::test]
async fn terminal_complete_original_retry_survives_reopen_without_reexecution_or_new_authority() {
    let env = Env::new().await;
    let req = to_assigned(&env, "6a", 1_000_000).await;
    let done = env.complete(&req, "succeeded");
    assert_eq!(
        env.b()
            .work_router_complete(&env.b.witness, &done, &NOW)
            .unwrap(),
        "terminal"
    );
    let before = env.b().audit().unwrap();
    *env.b.store.lock().unwrap() = Store::open(&env.b.path).unwrap();
    // Late identical reconciliation is lookup-only. It does not authorize a
    // second execution or disclosure at a refreshed deadline.
    let late = WorkClock {
        unix_s: Some(101),
        logical_us: Some(2_000_000),
    };
    assert_eq!(
        env.b()
            .work_router_complete(&env.b.witness, &done, &late)
            .unwrap(),
        "terminal"
    );
    assert_eq!(env.b().audit().unwrap(), before);
    let mut changed = done.clone();
    changed["summary"] = json!("different result");
    assert!(matches!(
        env.b()
            .work_router_complete(&env.b.witness, &changed, &late),
        Err(Error::Conflict(_))
    ));
    let stranger = node(&SecretKey::generate());
    assert!(matches!(
        env.b()
            .work_router_complete(&stranger.witness, &done, &late),
        Err(Error::Denied)
    ));
    // The identical retry committed its successful Unix clock high-water.
    assert!(
        env.b()
            .work_router_complete(&env.b.witness, &done, &NOW)
            .is_err()
    );
    // Current permission is still necessary even for exact retained bytes.
    env.b.authority.revoke_peer(env.b.witness.hub).unwrap();
    assert!(
        env.b()
            .work_router_complete(&env.b.witness, &done, &late)
            .is_err()
    );
    assert_eq!(env.b().audit().unwrap(), before);
    env.close().await;
}
