// Included into `private_admission_tests` (shares its Node fixture).

/// A retained session with one queued event and one unentered heard barrier.
fn retained(node: &Node) -> SurfaceSession {
    let session = node.connect(5, true);
    node.admit(&session, &start(1)).unwrap();
    node.admit(&session, &position(2)).unwrap().unwrap();
    session.retain_grant(&node.coglet, "actor", NOW).unwrap();
    assert_eq!(node.lock().state.private_events.len(), 2);
    session
}

fn discarded(node: &mut Node) {
    for reopened in [false, true] {
        if reopened {
            node.reopen();
        }
        let guard = node.lock();
        assert!(guard.state.retained_grants.is_empty(), "{reopened}");
        assert!(guard.state.private_events.is_empty(), "{reopened}");
        assert_eq!(guard.queued(), 0, "{reopened}");
    }
}

#[test]
fn retained_disconnect_keeps_only_the_queue_across_reopen() {
    let mut node = Node::owner(&id("coglet", 10), &["speech.position", "speech.start"]);
    let mut session = retained(&node);
    assert!(!node.lock().state.heard_pending.is_empty());
    session.disconnect();
    drop(session);
    // The rest of the session teardown still ran.
    assert!(node.lock().state.heard_pending.is_empty());
    assert_eq!(node.lock().queued(), 2);
    node.reopen();
    assert_eq!(node.lock().queued(), 2);
    assert!(node.lock().state.retained_grants.contains_key(&src()));
    node.lock()
        .revoke_retained_grants(Some((&src(), "actor")))
        .unwrap();
    assert_eq!(node.lock().queued(), 2);
    node.lock().revoke_retained_grants(None).unwrap();
    discarded(&mut node);
}

#[test]
fn retained_grant_is_bound_to_its_holder() {
    let mut node = Node::owner(&id("coglet", 10), &["speech.position", "speech.start"]);
    drop(retained(&node));
    node.lock()
        .revoke_retained_grants(Some((&src(), "other")))
        .unwrap();
    discarded(&mut node);
}

#[test]
fn retained_grant_does_not_survive_a_boot_change() {
    let mut node = Node::owner(&id("coglet", 10), &["speech.position", "speech.start"]);
    drop(retained(&node));
    node.reopen();
    {
        let mut guard = node.lock();
        assert_eq!(guard.queued(), 2);
        guard.test_clock_sample = Some(Arc::new(|| Ok(("boot-a".into(), 0))));
        guard.supervised_now().unwrap();
        guard.test_clock_sample = Some(Arc::new(|| Ok(("boot-b".into(), 5))));
        assert!(guard.fence_changed_boot_for_local_restart().unwrap());
    }
    discarded(&mut node);
}

#[test]
fn retained_grant_does_not_survive_a_kill() {
    let mut node = Node::owner(&id("coglet", 10), &["speech.position", "speech.start"]);
    let mut session = retained(&node);
    let kill = json!({"reason":"stop","correlation_id":"4".repeat(32)});
    assert_eq!(session.send(&frame("kill", kill), 140), 0);
    drop(session);
    discarded(&mut node);
}

#[test]
fn retained_grant_does_not_survive_an_ownership_transfer() {
    let (a, b) = (id("coglet", 10), id("coglet", 11));
    let mut node = Node::owner(&a, &["speech.position", "speech.start"]);
    drop(retained(&node));
    Saga::new(&a, &b, (1, 2), &["speech.start"], "e7").prepare(&node, Role::Old);
    discarded(&mut node);
}

#[cfg(feature = "native-engine")]
#[test]
fn retained_teardown_during_recovery_records_what_to_keep() {
    let node = Node::owner(&id("coglet", 10), &["speech.position", "speech.start"]);
    let _session = retained(&node);
    let mut guard = node.lock();
    // A detached writer is what an in-progress recovery looks like.
    let writer = guard.store.detach_writer().unwrap();
    guard.disconnect_surface_events(&src(), 5);
    assert!(guard.pending_surface_purges.contains(&(src(), 5, true)));
    let refused = guard.kill_surface_events(&src(), 5).unwrap_err();
    assert_eq!(refused, crate::surface::OBSERVATION_BACKPRESSURE);
    assert!(guard.pending_surface_purges.contains(&(src(), 5, false)));
    let kept = RuntimeService::purged_surface_state(&guard.state, &src(), 5, true)
        .unwrap()
        .unwrap();
    assert_eq!(kept.private_events.len(), 2);
    assert!(kept.retained_grants.contains_key(&src()));
    let killed = RuntimeService::purged_surface_state(&kept, &src(), 5, false)
        .unwrap()
        .unwrap();
    assert!(killed.private_events.is_empty() && killed.retained_grants.is_empty());
    guard.store = writer;
}
