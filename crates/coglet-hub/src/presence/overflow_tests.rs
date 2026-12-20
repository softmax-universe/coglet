use super::*;

fn status() -> Value {
    json!({
        "state": "running",
        "live_tree": Value::Null,
        "generation": 1,
        "step": 1,
        "pending": 0,
        "error": Value::Null
    })
}

#[test]
fn revision_and_dropped_u64_max_overflow_refuses_admission_without_wrap() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path().join("kernel.db")).unwrap();
    let cogent = format!("hub:{}", "bb".repeat(32));
    let owner = format!("hub:{}", "aa".repeat(32));
    let att = format!("coglet:{:064x}", 0);
    let worker = format!("coglet:{:064x}", 1);
    store
        .presence_init_cogent(
            &cogent,
            &att,
            &owner,
            &[
                PresenceMember {
                    coglet: att.clone(),
                    device: format!("{:064x}", 1),
                },
                PresenceMember {
                    coglet: worker.clone(),
                    device: format!("{:064x}", 1),
                },
            ],
            PresenceConfig {
                hold_cap: 2,
                ..PresenceConfig::default()
            },
        )
        .unwrap();

    // Revision u64::MAX refuses set with resource_exhausted (never wraps).
    store
        .presence_test_set_counters(&cogent, Some(u64::MAX), None)
        .unwrap();
    assert!(matches!(
        store.presence_set(
            &"aa".repeat(16),
            &json!({"cogent": cogent, "base": u64::MAX, "add": [worker], "remove": []}),
            &owner,
            None
        ),
        Err(Error::Full)
    ));

    // Fill hold + trigger early check-in at t=0, then fill to cap at t=1 (rate-limited),
    // then set dropped=u64::MAX -> overflow refuses admission!
    let sample = |ms| MonotonicSample {
        epoch: "e1".into(),
        ms,
    };
    let msg = |seq: u64| {
        json!({
            "id": format!("{seq:032x}"),
            "sender": worker,
            "event": {
                "source": worker,
                "kind": "test.report",
                "seq": seq,
                "logical_time": seq,
                "payload": {},
                "correlation_id": format!("{seq:032x}")
            }
        })
    };
    assert_eq!(
        store
            .presence_route_message(
                &cogent,
                &worker,
                &att,
                msg(0),
                |_| Some(status()),
                Some(&sample(0))
            )
            .unwrap(),
        MessageRouteOutcome::Held
    );
    assert!(matches!(
        store
            .presence_route_message(
                &cogent,
                &worker,
                &att,
                msg(1),
                |_| Some(status()),
                Some(&sample(0))
            )
            .unwrap(),
        MessageRouteOutcome::CheckInQueued(_)
    ));
    assert_eq!(
        store
            .presence_route_message(
                &cogent,
                &worker,
                &att,
                msg(2),
                |_| Some(status()),
                Some(&sample(1))
            )
            .unwrap(),
        MessageRouteOutcome::Held
    );
    assert_eq!(
        store
            .presence_route_message(
                &cogent,
                &worker,
                &att,
                msg(3),
                |_| Some(status()),
                Some(&sample(1))
            )
            .unwrap(),
        MessageRouteOutcome::Held
    );
    store
        .presence_test_set_counters(&cogent, None, Some((&worker, u64::MAX)))
        .unwrap();
    assert!(matches!(
        store.presence_route_message(
            &cogent,
            &worker,
            &att,
            msg(4),
            |_| Some(status()),
            Some(&sample(2))
        ),
        Err(Error::Full)
    ));
    assert_eq!(
        store.presence_hold_counts(&cogent, &worker).unwrap(),
        (2, u64::MAX)
    );
}
