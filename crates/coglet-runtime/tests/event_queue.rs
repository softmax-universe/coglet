use coglet_runtime::{CogletEventQueue, RouteDisposition, Snapshot};
use coglet_types::cable::{
    CABLE_ROUTES_PATH, CableRouteTable, HUB_REGISTRATION_PATH, HubRegistration, MailPattern,
    MailTarget, RouteRule, WireType,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn coglet_id() -> String {
    format!("coglet:{}", "b".repeat(64))
}

fn make_event(kind: &str, seq: u64, payload: Value) -> Value {
    json!({
        "source": format!("surface:{}", "1".repeat(64)),
        "kind": kind,
        "seq": seq,
        "logical_time": 100 + seq,
        "payload": payload,
        "correlation_id": "a".repeat(32),
    })
}

fn make_action(coglet: &str, capability: &str, id_char: char, args: Value) -> Value {
    let id = id_char.to_string().repeat(32);
    json!({
        "id": id,
        "coglet": coglet,
        "capability": capability,
        "args": args,
        "deadline": 500,
        "correlation_id": "c".repeat(32),
    })
}

#[test]
fn supervisor_interrupt_remains_pinned_after_full_stdin_handoff_to_worker() {
    let id = coglet_id();
    let mut queue = CogletEventQueue::new(id.clone(), 8).unwrap();

    // Default startup table routes `*` to Supervisor.
    let e0 = make_event("sensor.tick", 0, json!({"v": 1}));
    assert_eq!(
        queue.enqueue_inbound(e0.clone()).unwrap(),
        RouteDisposition::Delivered {
            target: MailTarget::Supervisor,
            ordinal: 0,
            bindings: Default::default(),
        }
    );
    assert_eq!(
        queue.batch_for(&MailTarget::Supervisor, 4).unwrap(),
        vec![e0]
    );
    queue.consume_for(&MailTarget::Supervisor, 1).unwrap();

    // Register worker "main" and hand `*` completely over to it.
    let worker_main = MailTarget::worker("main").unwrap();
    queue
        .register_worker(&MailTarget::Supervisor, "main")
        .unwrap();
    queue
        .set_routing_table(
            &MailTarget::Supervisor,
            CableRouteTable::handoff_all("main").unwrap(),
        )
        .unwrap();

    // Workers are refused if they attempt to hijack routing or register workers.
    assert!(
        queue
            .set_routing_table(&worker_main, CableRouteTable::default_supervisor())
            .is_err()
    );
    assert!(queue.register_worker(&worker_main, "rogue").is_err());

    // All inbound `stdin` events now go straight to worker "main".
    let e1 = make_event("sensor.tick", 1, json!({"v": 2}));
    let disp = queue.enqueue_inbound(e1.clone()).unwrap();
    assert!(matches!(
        disp,
        RouteDisposition::Delivered {
            target: MailTarget::Worker(ref w),
            ordinal: 0,
            ..
        } if w == "main"
    ));
    assert_eq!(queue.queue_len(&MailTarget::Supervisor).unwrap(), 0);
    assert_eq!(queue.batch_for(&worker_main, 4).unwrap(), vec![e1]);

    // Meanwhile, runtime interrupts remain pinned exclusively to the supervisor!
    let irq_seq = queue
        .interrupt_supervisor("watchdog.budget_warning", 250, json!({"remaining_us": 50}))
        .unwrap();
    assert_eq!(irq_seq, 0);
    assert_eq!(queue.pending_supervisor_interrupts(), 1);
    let irqs = queue.drain_supervisor_interrupts(4);
    assert_eq!(irqs.len(), 1);
    assert_eq!(irqs[0].reason, "watchdog.budget_warning");
}

#[test]
fn split_routing_hub_registration_and_snapshot_sync_enforce_boundaries() {
    let id = coglet_id();
    let mut queue = CogletEventQueue::new(id.clone(), 8).unwrap();
    queue
        .register_worker(&MailTarget::Supervisor, "metrics")
        .unwrap();
    queue
        .register_worker(&MailTarget::Supervisor, "work")
        .unwrap();

    let reg = HubRegistration {
        coglet_id: id.clone(),
        hub_address: "cog://hub/telemetry".into(),
        subscribes: vec!["system.*".into(), "metrics.*".into(), "task.*".into()],
        needs: vec!["metrics.rollup".into(), "task.complete".into()],
        owns: vec![],
    };
    let table = CableRouteTable::new(vec![
        RouteRule::new(
            MailPattern::parse_path("system.*").unwrap(),
            MailTarget::Supervisor,
        )
        .unwrap(),
        RouteRule::new(
            MailPattern::parse_path("metrics.{metric}")
                .unwrap()
                .with_field_bind("ms", "ms", WireType::Uint)
                .unwrap(),
            MailTarget::worker("metrics").unwrap(),
        )
        .unwrap(),
        RouteRule::new(
            MailPattern::parse_path("task.*").unwrap(),
            MailTarget::worker("work").unwrap(),
        )
        .unwrap(),
    ])
    .unwrap();

    // Sync atomically from a committed supervisor filesystem snapshot.
    let mut files = BTreeMap::new();
    files.insert(
        HUB_REGISTRATION_PATH.to_owned(),
        hex::encode(reg.to_json_bytes().unwrap()),
    );
    files.insert(
        CABLE_ROUTES_PATH.to_owned(),
        hex::encode(table.to_json_bytes().unwrap()),
    );
    let snap = Snapshot::new(files).unwrap();
    let receipt = queue
        .sync_from_supervisor_snapshot(&snap)
        .unwrap()
        .expect("new hub registration produces receipt");
    assert_eq!(receipt.epoch, 1);
    assert_eq!(receipt.hub_address, "cog://hub/telemetry");

    // Unsubscribed event kinds and reserved runtime events fail closed on ingress.
    assert!(
        queue
            .enqueue_inbound(make_event("rogue.event", 1, json!({})))
            .is_err()
    );
    assert!(
        queue
            .enqueue_inbound(make_event("runtime.timer", 2, json!({})))
            .is_err()
    );

    // Subscribed events split cleanly between supervisor and named workers.
    queue
        .enqueue_inbound(make_event("system.patch", 3, json!({"rev": 9})))
        .unwrap();
    let d_metric = queue
        .enqueue_inbound(make_event("metrics.p99", 4, json!({"ms": 17})))
        .unwrap();
    match d_metric {
        RouteDisposition::Delivered {
            target, bindings, ..
        } => {
            assert_eq!(target, MailTarget::Worker("metrics".into()));
            assert_eq!(bindings.extract::<String>("metric").unwrap(), "p99");
            assert_eq!(bindings.extract::<u64>("ms").unwrap(), 17);
        }
        RouteDisposition::Dropped => panic!("expected metric delivery"),
    }

    // Outbound actions from supervisor and workers merge onto stdout in commit order,
    // while undeclared capabilities or foreign coglet IDs are refused.
    let a0 = make_action(&id, "metrics.rollup", '1', json!({"p99": 17}));
    let a1 = make_action(&id, "task.complete", '2', json!({"ok": true}));
    assert_eq!(
        queue
            .emit_outbound(&MailTarget::worker("metrics").unwrap(), a0.clone())
            .unwrap(),
        0
    );
    assert_eq!(
        queue
            .emit_outbound(&MailTarget::Supervisor, a1.clone())
            .unwrap(),
        1
    );
    assert!(
        queue
            .emit_outbound(
                &MailTarget::Supervisor,
                make_action(&id, "undeclared.op", '3', json!({}))
            )
            .is_err()
    );

    let out = queue.drain_stdout(10);
    assert_eq!(out.len(), 2);
    assert_eq!(out[0].sender, MailTarget::Worker("metrics".into()));
    assert_eq!(out[0].action, a0);
    assert_eq!(out[1].sender, MailTarget::Supervisor);
    assert_eq!(out[1].action, a1);
}
