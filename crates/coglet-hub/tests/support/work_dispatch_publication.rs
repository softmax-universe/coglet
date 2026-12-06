//! Actual same-host encrypted NONPRIVATE dispatch, not provider/private qualification.
use super::*;
use coglet_proto::authority::publication::PublicationDrain;

fn published(rig: &Rig) -> LiveDriver {
    rig.driver(1)
        .with_publication_owner(rig.a.authority.clone(), "93".repeat(32))
        .unwrap()
}
fn active(n: &Node) -> i64 {
    rusqlite::Connection::open_with_flags(&n.path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM proto_publications WHERE active=1",
            [],
            |r| r.get(0),
        )
        .unwrap()
}
async fn retired(n: &Node) {
    within(5, async {
        while active(n) != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await;
}
fn drain(n: &Node, id: &str) -> PublicationDrain {
    let drain = PublicationDrain::new(&id.repeat(16), &"94".repeat(32)).unwrap();
    n.authority.begin_publication_drain(&drain).unwrap();
    assert!(!n.authority.publication_drain_ready(&drain).unwrap());
    drain
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn published_dispatch_original_deny_resets_before_retirement_and_revoke() {
    let mut rig = Rig::new(Mode::Scripted(None)).await;
    let id = rig.admit("91", DEADLINE, "original outbound");
    let driver = published(&rig);
    let task = rig.spawn_dispatch(&driver, &id, MsgKind::Request);
    let mut held = rig.next_held().await;
    let frame = read_request(&mut held).await;
    assert_eq!(frame["correlation_id"], id);
    assert_eq!(active(&rig.a), 1);
    assert!(rig.a.authority.revoke_peer(rig.a.witness.hub).is_err());
    assert!(matches!(
        rig.a.store.lock().unwrap().peering_latch_local_kill(),
        Err(Error::Unavailable)
    ));
    let cut = drain(&rig.a, "92");
    let out = within(5, task).await.unwrap();
    assert!(matches!(out, Err(Error::Denied)), "{out:?}");
    expect_stopped_code1(&mut held).await;
    retired(&rig.a).await;
    assert!(rig.a.authority.publication_drain_ready(&cut).unwrap());
    rig.a.authority.revoke_peer(rig.a.witness.hub).unwrap();
    assert_eq!(msg_row(&rig.a, &id), Some(("unknown".into(), 1)));
    assert_eq!(driver.available(), 1);
    rig.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn published_dispatch_partial_write_drain_preserves_incomplete_original_frame() {
    let mut rig = Rig::new(Mode::Scripted(Some(1024))).await;
    let id = rig.admit("95", DEADLINE, &"x".repeat(3000));
    let driver = published(&rig);
    let task = rig.spawn_dispatch(&driver, &id, MsgKind::Request);
    let mut held = rig.next_held().await;
    // No credit/read is issued. The original frame exceeds both configured windows.
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(!task.is_finished());
    assert_eq!(active(&rig.a), 1);
    assert!(rig.a.authority.revoke_peer(rig.a.witness.hub).is_err());
    let cut = drain(&rig.a, "96");
    assert!(matches!(within(5, task).await.unwrap(), Err(Error::Denied)));
    let mut buf = [0u8; 4096];
    let mut got = 0;
    let error = loop {
        match within(5, held.1.read(&mut buf)).await {
            Ok(Some(n)) => got += n,
            Ok(None) => panic!("full frame escaped drain"),
            Err(e) => break e,
        }
    };
    assert!(
        matches!(error,ReadError::Reset(c) if code(c)==1),
        "{error:?}"
    );
    assert!(got <= 1024, "{got}");
    retired(&rig.a).await;
    assert!(rig.a.authority.publication_drain_ready(&cut).unwrap());
    rig.a.authority.revoke_peer(rig.a.witness.hub).unwrap();
    assert_eq!(msg_row(&rig.a, &id), Some(("unknown".into(), 1)));
    rig.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn published_dispatch_success_retires_only_actual_exchange_and_preserves_plan() {
    let rig = Rig::new(Mode::Real).await;
    let id = rig.admit("97", DEADLINE, "public positive");
    let driver = published(&rig);
    let out = driver
        .dispatch(
            &rig.a.store,
            &rig.sess_a,
            WorkRole::Origin,
            &id,
            MsgKind::Request,
        )
        .await
        .unwrap();
    assert_eq!(out.as_deref(), Some("accepted"));
    retired(&rig.a).await;
    assert_eq!(msg_row(&rig.a, &id), Some(("accepted".into(), 1)));
    assert_eq!(driver.available(), 1);
    assert_eq!(
        rusqlite::Connection::open(&rig.a.path)
            .unwrap()
            .query_row("SELECT count(*) FROM proto_publications", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
    rig.a.authority.revoke_peer(rig.a.witness.hub).unwrap();
    rig.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn published_dispatch_deadline_after_poll_is_unknown_and_retired() {
    let mut rig = Rig::new(Mode::Scripted(None)).await;
    let id = rig.admit("98", 5000, "expires");
    let driver = published(&rig);
    let task = rig.spawn_dispatch(&driver, &id, MsgKind::Request);
    let mut held = rig.next_held().await;
    read_request(&mut held).await;
    assert_eq!(active(&rig.a), 1);
    rig.logical.store(5000, Ordering::SeqCst);
    let out = within(5, task).await.unwrap();
    assert!(matches!(out, Err(Error::DeadlineExceeded)), "{out:?}");
    expect_stopped_code1(&mut held).await;
    retired(&rig.a).await;
    assert_eq!(msg_row(&rig.a, &id), Some(("unknown".into(), 1)));
    rig.close().await;
}
