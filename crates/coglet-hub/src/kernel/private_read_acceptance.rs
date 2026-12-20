//! ADR-0038 authenticated current manage.read acceptance. This joined trace
//! preserves real adapter-produced history across both transfer directions;
//! local grants and historical replies never become inherited export authority.
//! Paired reference/mock conformance and heard-archive coverage are separate.
use super::*;

async fn read_path(link: &Link, host: &Host, actor: &str, path: &str) -> Value {
    let mut req = request(host, "manage.read", actor, 1200);
    req["params"]["path"] = json!(path);
    let correlation = req["correlation_id"].clone();
    let reply = link.session.request(req).await.unwrap();
    assert_eq!(reply["correlation_id"], correlation);
    reply
}

fn retained(host: &Host) -> (Vec<Value>, Vec<u8>) {
    let service = host.handler.share_service(&host.target).unwrap();
    let locked = service.lock().unwrap();
    (
        locked.records().to_vec(),
        locked.read_log(0, 65536).unwrap(),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_read_owner_only() {
    read_trace(81).await;
}
pub(super) async fn read_trace(seed: u8) {
    let mut fx = Fx::new();
    // Unique endpoint identities isolate concurrent scheduler admission, while
    // every reconnect below deliberately retains these SAME authenticated IDs.
    fx.hub = key(seed);
    fx.dev_a = key(seed + 1);
    fx.dev_b = key(seed + 2);
    let kernel = fx.open();
    let mut a = fx.reg_a();
    let mut b = fx.reg_b();
    a.delegation = delegation(&fx, &fx.a, &fx.dev_a);
    b.delegation = delegation(&fx, &fx.b, &fx.dev_b);
    kernel.register(a).await.unwrap();
    kernel.register(b).await.unwrap();
    let (alice, bob, subscriber, revoked) =
        (cog(&key(21)), cog(&key(22)), cog(&key(23)), cog(&key(24)));
    let actors = [
        alice.clone(),
        bob.clone(),
        subscriber.clone(),
        revoked.clone(),
    ];
    let old = Host::new(&fx, &fx.a, &fx.dev_a, &actors);
    let new = Host::new(&fx, &fx.b, &fx.dev_b, &actors);
    old.handler
        .provision_private_owner(
            &old.target,
            &fx.source,
            vec!["speech.end".into(), "speech.start".into()],
            BTreeSet::from([alice.clone(), revoked.clone()]),
        )
        .await
        .unwrap();
    new.handler
        .provision_private_observer(&new.target, &fx.source, 1)
        .await
        .unwrap();
    let step = old.commit_private(&fx);
    let before = retained(&old);
    let old_link = Link::connect(&fx, &old).await;
    let new_link = Link::connect(&fx, &new).await;
    let admitted = request(&old, "manage.read", &alice, 1201);
    let reply = old_link.session.request(admitted.clone()).await.unwrap();
    assert_eq!(
        reply["result"]["text"],
        format!("{PRIVATE_LOG}:{}", old.target)
    );
    assert_eq!(reply["correlation_id"], admitted["correlation_id"]);
    let record_path = format!("@step/{step}");
    let record = read_path(&old_link, &old, &alice, &record_path).await;
    assert!(
        record["result"]["text"]
            .as_str()
            .unwrap()
            .contains("speech.start"),
        "{record}"
    );
    // Actors have valid peer/method/target/delegation/scope grants. The absent
    // private owner binding must independently deny every observation channel.
    for actor in [&bob, &subscriber] {
        all_denied(&old_link, &old, actor).await;
        for path in [
            PRIVATE_PATH,
            &record_path,
            "/logs/private-derived",
            "@step/999999999",
        ] {
            denial(&read_path(&old_link, &old, actor, path).await);
        }
    }
    // Revocation changes only local private authority, leaving ordinary grants.
    assert!(
        read_path(&old_link, &old, &revoked, PRIVATE_PATH)
            .await
            .get("result")
            .is_some()
    );
    old.handler
        .unbind_private_actor(&old.target, &fx.source, &revoked)
        .await
        .unwrap();
    denial(&read_path(&old_link, &old, &revoked, PRIVATE_PATH).await);
    // Reusing a captured successful correlation cannot replay another actor's
    // contents. The error still binds this exact incoming request correlation.
    let mut replay = admitted.clone();
    replay["context"]["actor"] = json!(subscriber);
    let denied = old_link.session.request(replay).await.unwrap();
    denial(&denied);
    assert_eq!(denied["correlation_id"], admitted["correlation_id"]);
    let mut other_target = admitted.clone();
    other_target["target"] = json!(new.target);
    denial(&old_link.session.request(other_target).await.unwrap());
    let mut wrong_ticket = admitted.clone();
    wrong_ticket["context"]["ticket"] = json!(id(1202));
    denial(&old_link.session.request(wrong_ticket).await.unwrap());
    let mut bad_range = admitted.clone();
    bad_range["params"]["offset"] = json!(u64::MAX);
    let bad_range = old_link.session.request(bad_range).await.unwrap();
    let absent = read_path(&old_link, &old, &alice, "@step/999999999").await;
    denial(&bad_range);
    denial(&absent);
    assert_eq!(
        bad_range["error"], absent["error"],
        "private range/existence oracle"
    );

    let prep = kernel
        .prepare_private_transfer(
            "admin",
            fx.req(1203, &fx.a, 1, &fx.b, &["speech.start"]),
            &fx.hub,
        )
        .await
        .unwrap();
    for host in [&old, &new] {
        host.handler.pin_private_transfer(&prep).await.unwrap();
    }
    let acks = [
        old.handler
            .prepare_private_transfer(&prep, &old.key)
            .await
            .unwrap(),
        new.handler
            .prepare_private_transfer(&prep, &new.key)
            .await
            .unwrap(),
    ];
    for host in [&old, &new] {
        assert!(
            host.handler
                .authorize_private_export(&host.target, &fx.source, "speech.start", &alice)
                .is_err()
        );
    }
    let cert = fx
        .open()
        .commit_private_transfer("admin", &id(1203), &acks, &fx.hub)
        .await
        .unwrap();
    for host in [&old, &new] {
        host.handler.commit_private_transfer(&cert).await.unwrap();
    }
    // SAME live sessions, valid grants, and exact original ID cannot resurrect
    // the old result. The new owner receives no old journal or actor authority.
    denial(&old_link.session.request(admitted.clone()).await.unwrap());
    denial(&read_path(&new_link, &new, &bob, PRIVATE_PATH).await);
    new.handler
        .bind_private_actor(&new.target, &fx.source, 2, &bob)
        .await
        .unwrap();
    denial(&read_path(&new_link, &new, &bob, &record_path).await);
    assert!(
        new.handler
            .bind_private_actor(&new.target, &fx.source, 1, &alice)
            .await
            .is_err()
    );
    let probe = SurfaceSession::with_service(
        SurfaceBinding::new(fx.source.clone(), vec![new.target.clone()]).unwrap(),
        new.handler.share_service(&new.target).unwrap(),
    )
    .unwrap();
    assert_eq!(
        probe.grant_epoch(),
        0,
        "transfer/binding never install an adapter lease"
    );
    drop(probe);
    let fresh_step = new.commit_private(&fx);
    positive(&new_link, &new, &bob, fresh_step).await;
    assert_eq!(
        retained(&old),
        before,
        "offline history must remain byte-identical"
    );
    let b_history = retained(&new);

    let reverse = kernel
        .prepare_private_transfer(
            "admin",
            fx.req(1204, &fx.b, 2, &fx.a, &["speech.start"]),
            &fx.hub,
        )
        .await
        .unwrap();
    for host in [&old, &new] {
        host.handler.pin_private_transfer(&reverse).await.unwrap();
    }
    let reverse_acks = [
        old.handler
            .prepare_private_transfer(&reverse, &old.key)
            .await
            .unwrap(),
        new.handler
            .prepare_private_transfer(&reverse, &new.key)
            .await
            .unwrap(),
    ];
    let reversed = kernel
        .commit_private_transfer("admin", &id(1204), &reverse_acks, &fx.hub)
        .await
        .unwrap();
    for host in [&old, &new] {
        host.handler
            .commit_private_transfer(&reversed)
            .await
            .unwrap();
    }
    old.handler
        .bind_private_actor(&old.target, &fx.source, 3, &alice)
        .await
        .unwrap();
    let current = old
        .handler
        .authorize_private_export(&old.target, &fx.source, "speech.start", &alice)
        .unwrap();
    assert_eq!(current.epoch(), 3);
    old.handler.recheck_private_export(&current).unwrap();
    drop(current);
    // A->B->A cannot inherit A1 or B2 archives, even when the same actor is
    // explicitly rebound at A3. Classify retained records, not request assertions.
    for path in [PRIVATE_PATH, &record_path, "/logs/private-derived"] {
        denial(&read_path(&old_link, &old, &alice, path).await);
        denial(&read_path(&new_link, &new, &bob, path).await);
    }
    assert_eq!(retained(&old), before);
    assert_eq!(retained(&new), b_history);
    for host in [&old, &new] {
        host.handler.commit_private_transfer(&cert).await.unwrap();
    }
    denial(&old_link.session.request(admitted.clone()).await.unwrap());
    old_link.close().await;
    new_link.close().await;
    let old = old.reopen(&fx.source).await;
    let new = new.reopen(&fx.source).await;
    let old_link = Link::connect(&fx, &old).await;
    let new_link = Link::connect(&fx, &new).await;
    denial(&old_link.session.request(admitted).await.unwrap());
    all_denied(&new_link, &new, &bob).await;
    assert_eq!(retained(&old), before);
    assert_eq!(retained(&new), b_history);
    assert_eq!(
        kernel
            .private_policy(&fx.source)
            .await
            .unwrap()
            .unwrap()
            .epoch,
        3
    );
    old_link.close().await;
    new_link.close().await;
}
