// Included into `private_admission_tests` (shares its Node fixture).

/// A retained session with one queued event and one unentered heard barrier.
fn retained(node: &Node) -> SurfaceSession {
    let session = node.connect(5, true);
    node.admit(&session, &start(1)).unwrap();
    node.admit(&session, &position(2)).unwrap().unwrap();
    session.retain_grant(&node.coglet, NOW).unwrap();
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
    node.lock().revoke_retained_grants(Some(&src())).unwrap();
    assert_eq!(node.lock().queued(), 2);
    node.lock().revoke_retained_grants(None).unwrap();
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
