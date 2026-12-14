//! Runtime-side ADR-0045 & ADR-0036 presence tracker verification tests.
use coglet_runtime::PresenceTracker;
use serde_json::{Value, json};

fn cogent() -> String {
    format!("hub:{}", "aa".repeat(32))
}

fn coglet(idx: usize) -> String {
    format!("coglet:{idx:064x}")
}

fn changed_frame(corr: &str, cogent: &str, attention: &str, present: &[&str], rev: u64) -> Value {
    json!({
        "method": "presence.changed",
        "target": Value::Null,
        "correlation_id": corr,
        "timeout_ms": 5000,
        "params": {
            "cogent": cogent,
            "attention": attention,
            "present": present,
            "limit": 4,
            "revision": rev
        },
        "context": {"actor": cogent}
    })
}

#[test]
fn presence_local_delivery_forwards_absent_to_router_and_fails_closed_before_sync() {
    let hub = cogent();
    let att = coglet(0);
    let present_c = coglet(1);
    let absent_c = coglet(2);
    let mut tracker = PresenceTracker::new(
        hub.clone(),
        [att.clone(), present_c.clone(), absent_c.clone()],
    );

    // Before learning presence from the router, fail closed (forward to router).
    assert!(tracker.should_forward_to_router(&absent_c, &att));
    assert!(tracker.should_forward_to_router(&present_c, &att));
    assert!(!tracker.should_forward_to_router(&att, &att));

    // Apply router-originated presence.changed.
    let frame = changed_frame(&"01".repeat(16), &hub, &att, &[&present_c], 1);
    assert_eq!(tracker.apply_changed(&hub, &frame).unwrap(), json!({}));

    // Absent coglet sending to same-runtime attention MUST forward to router.
    assert!(tracker.should_forward_to_router(&absent_c, &att));
    // Present coglet sending to attention delivers immediately locally.
    assert!(!tracker.should_forward_to_router(&present_c, &att));
    // Traffic to non-attention destinations is unaffected.
    assert!(!tracker.should_forward_to_router(&absent_c, &present_c));
    assert!(!tracker.should_forward_to_router(&att, &att));

    // Stale revision does not roll back newer presence snapshot.
    let stale = changed_frame(&"02".repeat(16), &hub, &att, &[], 0);
    assert_eq!(tracker.apply_changed(&hub, &stale).unwrap(), json!({}));
    assert_eq!(tracker.snapshot().unwrap().revision, 1);
    assert_eq!(tracker.snapshot().unwrap().present, vec![present_c]);
}

#[test]
fn presence_runtime_rejects_non_router_notifications_and_deduplicates() {
    let hub = cogent();
    let impostor = format!("hub:{}", "ff".repeat(32));
    let att = coglet(0);
    let worker = coglet(1);
    let mut tracker = PresenceTracker::new(hub.clone(), [att.clone(), worker.clone()]);

    // Non-router sender is rejected for changed, check_in, and forwarded request!
    let chg = changed_frame(&"10".repeat(16), &hub, &att, &[&worker], 1);
    assert_eq!(
        tracker.apply_changed(&impostor, &chg).unwrap_err(),
        "permission_denied"
    );

    let ci = json!({
        "method": "presence.check_in",
        "target": Value::Null,
        "correlation_id": "11".repeat(16),
        "timeout_ms": 5000,
        "params": {
            "cogent": hub,
            "coglet": worker,
            "status": {
                "state": "running",
                "live_tree": Value::Null,
                "generation": 1,
                "step": 2,
                "pending": 0,
                "error": Value::Null
            },
            "held": [],
            "dropped": 0
        },
        "context": {"actor": hub}
    });
    assert_eq!(
        tracker.apply_check_in(&impostor, &ci).unwrap_err(),
        "permission_denied"
    );

    // Valid check_in applies once; identical retry deduplicates cleanly!
    assert_eq!(tracker.apply_check_in(&hub, &ci).unwrap(), json!({}));
    assert_eq!(tracker.apply_check_in(&hub, &ci).unwrap(), json!({}));
    assert_eq!(tracker.check_ins().len(), 1);

    // Conflicting reuse of same correlation_id fails conflict!
    let mut conflicting = ci.clone();
    conflicting["params"]["dropped"] = json!(5);
    assert_eq!(
        tracker.apply_check_in(&hub, &conflicting).unwrap_err(),
        "conflict"
    );

    // Forwarded presence.request from router applies once and deduplicates!
    let fwd = json!({
        "method": "presence.request",
        "target": Value::Null,
        "correlation_id": "12".repeat(16),
        "timeout_ms": 5000,
        "params": {
            "cogent": hub,
            "coglet": worker,
            "urgency": "high",
            "reason": "help needed"
        },
        "context": {"actor": worker}
    });
    assert_eq!(
        tracker
            .apply_forwarded_request(&impostor, &fwd)
            .unwrap_err(),
        "permission_denied"
    );
    assert_eq!(
        tracker.apply_forwarded_request(&hub, &fwd).unwrap(),
        json!({})
    );
    assert_eq!(
        tracker.apply_forwarded_request(&hub, &fwd).unwrap(),
        json!({})
    );
    assert_eq!(tracker.forwarded_requests().len(), 1);
}

#[test]
fn presence_runtime_stamps_request_strictly_from_hosted_binding() {
    let hub = cogent();
    let hosted = coglet(1);
    let unhosted = coglet(9);
    let tracker = PresenceTracker::new(hub.clone(), [hosted.clone()]);

    let req = tracker
        .build_stamped_request(
            &hosted,
            "low",
            &"é".repeat(512),
            &"20".repeat(16),
            5000,
            None,
        )
        .unwrap();
    assert_eq!(req["params"]["coglet"], hosted);
    assert_eq!(req["context"]["actor"], hosted);
    assert_eq!(req["params"]["cogent"], hub);

    // Unhosted coglet cannot be stamped.
    assert!(
        tracker
            .build_stamped_request(&unhosted, "low", "hi", &"21".repeat(16), 5000, None)
            .unwrap_err()
            .starts_with("permission_denied")
    );

    // > 1024 UTF-8 bytes rejected fail-closed.
    assert!(
        tracker
            .build_stamped_request(
                &hosted,
                "low",
                &"é".repeat(513),
                &"22".repeat(16),
                5000,
                None
            )
            .unwrap_err()
            .starts_with("invalid_argument")
    );
}
