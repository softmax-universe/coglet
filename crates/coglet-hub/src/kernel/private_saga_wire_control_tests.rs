//! Positive counterpart to the joined revoked empty-cursor case. Holding a
//! successful real receiver return must not itself imply reset/deadline failure.
use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ownership_authenticated_tail_cursor_hold_authorized_control() {
    let mut fx = Fx::new();
    fx.hub = key(60);
    fx.dev_a = key(61);
    let k = fx.open();
    let mut registration = fx.reg_a();
    registration.delegation = delegation(&fx, &fx.a, &fx.dev_a);
    k.register(registration).await.unwrap();
    let actor = cog(&key(21));
    let host = Host::new(&fx, &fx.a, &fx.dev_a, std::slice::from_ref(&actor));
    host.handler
        .provision_private_owner(
            &host.target,
            &fx.source,
            vec!["speech.end".into(), "speech.start".into()],
            BTreeSet::from([actor.clone()]),
        )
        .await
        .unwrap();
    host.commit_private(&fx);
    let link = Link::connect(&fx, &host).await;
    host.gate.hold.store(true, Ordering::SeqCst);
    let mut req = request(&host, "manage.tail_log", &actor, 924);
    let high = host
        .handler
        .share_service(&host.target)
        .unwrap()
        .lock()
        .unwrap()
        .log_highwater();
    req["params"]["from_offset"] = json!(high);
    let (mut send, mut recv) = link.connection.open_bi().await.unwrap();
    coglet_proto::wire::write_frame(&mut send, &req)
        .await
        .unwrap();
    coglet_proto::wire::write_frame(
        &mut send,
        &json!({"type":"credit", "correlation_id":req["correlation_id"], "bytes":65536}),
    )
    .await
    .unwrap();
    // Deliberately retain the open credit direction. The wrapper asserts the
    // actual successful cursor before it signals this gate.
    tokio::time::timeout(Duration::from_secs(5), async {
        while !host.gate.entered.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    host.gate.release();
    let cursor = tokio::time::timeout(
        Duration::from_secs(2),
        coglet_proto::wire::read_frame(&mut recv),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        cursor,
        json!({"type":"reply", "correlation_id":req["correlation_id"], "result":{"next_offset":high}})
    );
    assert!(
        tokio::time::timeout(Duration::from_secs(2), recv.read(&mut [0u8; 1]))
            .await
            .unwrap()
            .unwrap()
            .is_none(),
        "authorized cursor must reach actual FIN, not reset"
    );
    let _ = send.reset(0u32.into());
    link.close().await;
}
