// Included into the real private admission/WAL fixture.
fn ingress_context(
    session: &SurfaceSession,
    epoch: u64,
    event_id: &str,
    event: &Value,
) -> crate::PrivateIngressContext {
    session
        .private_ingress_context(
            "person:original",
            "node:original",
            "peer:original",
            "alice",
            epoch,
            event_id,
            event,
        )
        .unwrap()
}

#[test]
fn trusted_local_original_receipt_is_joined_and_survives_reopen() {
    let a = id("coglet", 10);
    let mut node = Node::owner(&a, &["speech.start"]);
    node.lock().private_bind_actor(&src(), 1, "alice").unwrap();
    let session = node.connect(90, false);
    let mut event = start(1);
    let original = event.clone();
    let context = ingress_context(&session, 1, "original-event-id", &event);
    // Mutating the caller's buffer after capture cannot substitute the event.
    event["payload"]["utterance"] = json!("f".repeat(32));
    let receipt = node
        .lock()
        .admit_private_ingress(&session, context, NOW)
        .unwrap();
    assert_eq!(receipt.event, original);
    assert_eq!(receipt.person, "person:original");
    assert_eq!(receipt.node, "node:original");
    assert_eq!(receipt.peer, "peer:original");
    assert_eq!(receipt.actor, "alice");
    assert_eq!(receipt.source, src());
    assert_eq!(receipt.owner_epoch, 1); // NOT adapter epoch 90.
    assert_eq!(node.lock().queued(), 1);
    assert_eq!(
        node.lock()
            .state
            .private_events
            .values()
            .next()
            .unwrap()
            .event,
        original
    );
    assert_eq!(
        node.lock().store.state().unwrap()["private_ingress_receipts"]["original-event-id"],
        serde_json::to_value(&receipt).unwrap()
    );
    drop(session);
    node.reopen();
    assert_eq!(
        node.lock().private_ingress_receipt("original-event-id"),
        Some(receipt)
    );
    assert_eq!(
        node.lock().queued(),
        0,
        "historical receipt is not a live delivery permit"
    );
}

#[test]
fn trusted_local_stale_owner_revoke_reconnect_expiry_deny_without_commit() {
    for mode in [
        "owner",
        "revoke",
        "rebind",
        "transfer",
        "reconnect",
        "expiry",
        "source",
        "kind",
        "other-coordinator",
        "disconnect",
        "grant-replacement",
    ] {
        let a = id("coglet", 10);
        let node = Node::owner(&a, &["speech.start"]);
        node.lock().private_bind_actor(&src(), 1, "alice").unwrap();
        let mut session = node.connect(9, false);
        let mut event = start(1);
        if mode == "source" {
            event["source"] = json!(id("surface", 71));
        }
        if mode == "kind" {
            event["kind"] = json!("speech.position");
        }
        let context = ingress_context(&session, 1, mode, &event);
        let mut now = NOW;
        let mut replacement = None;
        match mode {
            "owner" => {
                node.lock()
                    .state
                    .private_bindings
                    .get_mut(&src())
                    .unwrap()
                    .epoch = 2;
            }
            "revoke" => {
                node.lock().private_unbind_actor(&src(), "alice").unwrap();
            }
            "rebind" => {
                node.lock().private_unbind_actor(&src(), "alice").unwrap();
                node.lock().private_bind_actor(&src(), 1, "alice").unwrap();
            }
            "transfer" => {
                Saga::new(&a, &id("coglet", 11), (1, 2), &["speech.start"], "d5")
                    .prepare(&node, Role::Old);
            }
            "reconnect" => {
                replacement = Some(node.connect(10, false));
            }
            "expiry" => {
                now = 100_000_000;
            }
            "disconnect" => {
                session.disconnect();
            }
            "grant-replacement" => {
                let grants = json!({"epoch":10,"entries":[{"coglet":a,"operations":["speech.start"],"resources":["audio.mic","audio.speaker"],"expires":100_000_000}],"correlation_id":"3".repeat(32)});
                assert_eq!(session.send(&frame("grants", grants), NOW), 0);
            }
            _ => {}
        }
        let other = Node::owner(&a, &["speech.start"]);
        let target = if mode == "other-coordinator" {
            &other
        } else {
            &node
        };
        let before = target.snapshot();
        assert!(
            target
                .lock()
                .admit_private_ingress(&session, context, now)
                .is_err(),
            "{mode}"
        );
        assert_eq!(target.snapshot(), before, "{mode}: no WAL/state mutation");
        assert!(target.lock().private_ingress_receipt(mode).is_none());
        drop(replacement);
    }
}

#[test]
fn trusted_local_context_cannot_move_to_new_session_and_duplicate_id_is_inert() {
    let a = id("coglet", 10);
    let node = Node::owner(&a, &["speech.start"]);
    node.lock().private_bind_actor(&src(), 1, "alice").unwrap();
    let first = node.connect(5, false);
    let context = ingress_context(&first, 1, "event-one", &start(1));
    let second = node.connect(6, false);
    let before = node.snapshot();
    assert!(
        node.lock()
            .admit_private_ingress(&second, context, NOW)
            .is_err()
    );
    assert_eq!(node.snapshot(), before);
    let context = ingress_context(&second, 1, "event-one", &start(1));
    node.lock()
        .admit_private_ingress(&second, context, NOW)
        .unwrap();
    let context = ingress_context(&second, 1, "event-one", &start(2));
    let before = node.snapshot();
    assert!(
        node.lock()
            .admit_private_ingress(&second, context, NOW)
            .is_err()
    );
    assert_eq!(node.snapshot(), before);
}
#[test]
fn trusted_local_busy_commit_gate_denies_without_commit() {
    let a = id("coglet", 10);
    let node = Node::owner(&a, &["speech.start"]);
    node.lock().private_bind_actor(&src(), 1, "alice").unwrap();
    let session = node.connect(9, false);
    let context = ingress_context(&session, 1, "busy-gate", &start(1));
    let gate = node.lock().surface_commit_gate.clone();
    let held = gate.lock().unwrap();
    let before = node.snapshot();
    assert!(node.lock().admit_private_ingress(&session, context, NOW).is_err());
    assert_eq!(node.snapshot(), before);
    drop(held);
}
