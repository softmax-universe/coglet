use coglet_runtime::{
    Router,
    mail_routing::{
        CogletMailRouter, ExternalWorkerCapability, LocalCaller, MAX_LOCAL_MAILBOX_DEPTH,
        WorkerSelfRoutePolicy,
    },
};
use coglet_types::{
    Event, ProfileMap, Value,
    mail_routing::{ErlangMailTable, ErlangSendTemplate, RouteTarget, RoutingPatch, RoutingUpdate},
};
use serde_json::json;
use std::collections::BTreeSet;

fn hex64(ch: char) -> String {
    ch.to_string().repeat(64)
}

fn make_event(seq: u64, kind: &str, entries: &[(&str, Value)]) -> Event {
    let mut payload = ProfileMap::new();
    for (k, v) in entries {
        payload.insert((*k).to_owned(), v.clone());
    }
    Event {
        source: format!("surface:{}", hex64('9')),
        kind: kind.to_owned(),
        seq,
        logical_time: seq * 10,
        payload,
        correlation_id: "a".repeat(32),
    }
}

#[test]
fn runtime_router_drains_into_mail_router_and_subtables_enforce_narrowing_and_cycle_safety() {
    let sup_id = format!("coglet:{}", hex64('1'));
    let mut arrival = Router::new(32).unwrap();
    let mut router = CogletMailRouter::new(&sup_id).unwrap();
    router.register_local_worker("alpha").unwrap();
    router.register_local_worker("beta").unwrap();
    router.register_local_worker("audit").unwrap();

    let sup_rev0 = router.supervisor_table().revision_sha256();
    router
        .apply_local_update(
            &LocalCaller::Supervisor,
            &RoutingUpdate {
                base_revision: sup_rev0,
                patch: RoutingPatch::Replace {
                    source: r#"
                        receive
                            {metrics, _, #{urgent := true}} -> self;
                            {metrics, Metric: str, #{sample := Sample: i64}} -> worker("alpha");
                            {billing, Invoice: str} -> worker("audit");
                            Msg -> self
                        end
                    "#
                    .into(),
                },
            },
        )
        .unwrap();

    router
        .grant_worker_self_routing(
            "alpha",
            WorkerSelfRoutePolicy {
                delegable_workers: BTreeSet::from(["beta".to_owned()]),
            },
        )
        .unwrap();
    router
        .grant_worker_self_routing(
            "beta",
            WorkerSelfRoutePolicy {
                delegable_workers: BTreeSet::from(["alpha".to_owned()]),
            },
        )
        .unwrap();

    let alpha_base = router.worker_subtable("alpha").unwrap().revision_sha256();
    router
        .apply_local_update(
            &LocalCaller::Worker("alpha".into()),
            &RoutingUpdate {
                base_revision: alpha_base,
                patch: RoutingPatch::Replace {
                    source: r#"
                        receive
                            {metrics, cpu, #{sample := S: i64}} -> self;
                            Msg -> worker("beta")
                        end
                    "#
                    .into(),
                },
            },
        )
        .unwrap();
    let beta_base = router.worker_subtable("beta").unwrap().revision_sha256();
    router
        .apply_local_update(
            &LocalCaller::Worker("beta".into()),
            &RoutingUpdate {
                base_revision: beta_base,
                patch: RoutingPatch::Replace {
                    source: r#"Msg -> worker("alpha")"#.into(),
                },
            },
        )
        .unwrap();

    // Enqueue events into core `coglet_runtime::Router` and drain directly into `CogletMailRouter`.
    let src = format!("surface:{}", hex64('9'));
    for (seq, kind, payload) in [
        (
            1u64,
            "metrics.latency",
            json!({"urgent": true, "sample": 99}),
        ),
        (2, "billing.inv_42", json!({})),
        (3, "metrics.cpu", json!({"sample": 12})),
        (4, "metrics.disk", json!({"sample": 55})),
    ] {
        arrival
            .enqueue(json!({
                "source": src,
                "kind": kind,
                "seq": seq,
                "logical_time": seq * 10,
                "payload": payload,
                "correlation_id": "a".repeat(32),
            }))
            .unwrap();
    }
    let drained = arrival.drain_into_mail_router(&mut router, 16).unwrap();
    assert!(arrival.is_empty());
    let targets: Vec<RouteTarget> = drained.into_iter().map(|(_, t, _)| t).collect();
    assert_eq!(
        targets,
        vec![
            RouteTarget::SelfSupervisor,
            RouteTarget::Worker("audit".into()),
            RouteTarget::Worker("alpha".into()),
            RouteTarget::Worker("beta".into()),
        ]
    );

    // Narrowing `alpha`'s `WorkerSelfRoutePolicy` to empty `delegable_workers` scrubs `beta` from `alpha`'s sub-table!
    router
        .grant_worker_self_routing("alpha", WorkerSelfRoutePolicy::default())
        .unwrap();
    let (t_after_narrow, _) = router
        .route_and_destructure_local(make_event(
            5,
            "metrics.disk",
            &[("sample", Value::Integer(77.into()))],
        ))
        .unwrap();
    assert_eq!(t_after_narrow, RouteTarget::Worker("alpha".into()));
}

#[test]
fn consume_local_drains_capacity_and_structures_validated_outbound_events_and_actions() {
    let sup_id = format!("coglet:{}", hex64('2'));
    let mut router = CogletMailRouter::new(&sup_id).unwrap();
    router.register_local_worker("rollup").unwrap();

    let rev0 = router.supervisor_table().revision_sha256();
    router
        .apply_local_update(
            &LocalCaller::Supervisor,
            &RoutingUpdate {
                base_revision: rev0,
                patch: RoutingPatch::Replace {
                    source: r#"
                        receive
                            {metrics, Metric: str, #{sample := Sample: u64}} -> worker("rollup");
                            Msg -> self
                        end
                    "#
                    .into(),
                },
            },
        )
        .unwrap();

    let rollup_target = RouteTarget::Worker("rollup".into());
    let send_ev_tpl = ErlangSendTemplate::parse(
        r#"stdout ! {metrics, summary, #{metric => Metric, value => Sample}}"#,
    )
    .unwrap();
    let send_act_tpl = ErlangSendTemplate::parse(
        r#"stdout ! {metrics, flush, #{metric => Metric, last => Sample}}"#,
    )
    .unwrap();

    for i in 1..=(MAX_LOCAL_MAILBOX_DEPTH as u64 * 2 + 40) {
        let (target, bindings) = router
            .route_and_destructure_local(make_event(
                i,
                "metrics.iop_rate",
                &[("sample", Value::Integer(i.into()))],
            ))
            .unwrap();
        assert_eq!(target, rollup_target);
        if i == 1 {
            let out_ev = CogletMailRouter::structure_outbound_event(
                &send_ev_tpl,
                &bindings,
                &format!("surface:{}", hex64('8')),
                1,
                100,
                &"b".repeat(32),
            )
            .unwrap();
            assert_eq!(out_ev.kind, "metrics.summary");
            let out_act = router
                .structure_outbound_action(
                    &send_act_tpl,
                    &bindings,
                    &"c".repeat(32),
                    5_000_000,
                    &"b".repeat(32),
                )
                .unwrap();
            assert_eq!(out_act.capability, "metrics.flush");
        }
        if router.queue_len_local(&rollup_target).unwrap() == 100 {
            assert_eq!(
                router.consume_local(&rollup_target, 100).unwrap().len(),
                100
            );
        }
    }
}

#[test]
fn hub_shadow_stays_synchronized_across_abort_prefix_narrowing_revocation_and_reserved_domains() {
    let sup_id = format!("coglet:{}", hex64('3'));
    let ext_worker = format!("coglet:{}", hex64('4'));
    let mut router = CogletMailRouter::new(&sup_id).unwrap();

    // Every reserved private-store and control domain is blocked at capability grant time.
    for reserved in [
        "speech",
        "runtime",
        "action",
        "mail",
        "health",
        "location",
        "person",
        "media",
        "people",
        "messaging",
    ] {
        assert!(
            router
                .grant_external_worker(ExternalWorkerCapability {
                    worker_coglet_id: ext_worker.clone(),
                    generation: 1,
                    allowed_prefixes: BTreeSet::from([reserved.to_owned()]),
                })
                .is_err(),
            "reserved prefix {reserved} must be rejected"
        );
    }

    router
        .grant_external_worker(ExternalWorkerCapability {
            worker_coglet_id: ext_worker.clone(),
            generation: 1,
            allowed_prefixes: BTreeSet::from(["metrics".to_owned(), "billing".to_owned()]),
        })
        .unwrap();

    let table_v1 = format!(
        r#"
        receive
            {{metrics, M: str}} -> worker("{ext_worker}");
            {{billing, B: str}} -> worker("{ext_worker}");
            Msg -> self
        end
        "#
    );
    let (_act1, rev1) = router
        .stage_hub_routing_replace(&table_v1, &"1".repeat(32), 5_000_000, &"2".repeat(32))
        .unwrap();
    // Double-staging while an update is unacknowledged fails closed instead of overwriting pending_hub_table!
    assert!(
        router
            .stage_hub_routing_diff(&table_v1, &"3".repeat(32), 5_000_000, &"4".repeat(32))
            .is_err()
    );
    router.abort_pending_hub_routing();
    let (_act1_retry, rev1_retry) = router
        .stage_hub_routing_diff(&table_v1, &"3".repeat(32), 5_000_000, &"4".repeat(32))
        .unwrap();
    assert_eq!(rev1, rev1_retry);
    router.ack_hub_routing(&rev1).unwrap();

    // Narrowing generation 2 to `["metrics"]` scrubs `{billing, B: str}` back to `self` in `hub_table_shadow`!
    router
        .grant_external_worker(ExternalWorkerCapability {
            worker_coglet_id: ext_worker.clone(),
            generation: 2,
            allowed_prefixes: BTreeSet::from(["metrics".to_owned()]),
        })
        .unwrap();
    let expected_narrowed = ErlangMailTable::parse(&format!(
        r#"
        receive
            {{metrics, M: str}} -> worker("{ext_worker}");
            {{billing, B: str}} -> self;
            Msg -> self
        end
        "#
    ))
    .unwrap();
    assert_eq!(router.hub_table_shadow(), &expected_narrowed);

    // Revoking `ext_worker` scrubs all remaining `ext_worker` clauses in `hub_table_shadow` to `self`!
    router.revoke_external_worker(&ext_worker);
    assert!(router.hub_table_shadow().referenced_workers().is_empty());
}
trait Revision {
    fn revision_sha256(&self) -> String;
}
impl Revision for ErlangMailTable {
    fn revision_sha256(&self) -> String {
        coglet_runtime::mail_routing::table_revision(self)
    }
}
fn setup() -> serde_json::Value {
    let cases: serde_json::Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone()
}

fn configure(service: &mut coglet_runtime::RuntimeService) {
    service
        .update_mail_routing(|r| {
            r.register_local_worker("alpha")?;
            r.apply_local_update(
                &LocalCaller::Supervisor,
                &RoutingUpdate {
                    base_revision: r.supervisor_table().revision_sha256(),
                    patch: RoutingPatch::Replace {
                        source: "receive {metrics, *} -> worker(\"alpha\"); Msg -> self end".into(),
                    },
                },
            )?;
            Ok(())
        })
        .unwrap();
}

#[test]
fn durable_mail_admission_and_cas_consumption_survive_reopen() {
    use coglet_runtime::RuntimeService;
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("mail.wal");
    let setup = setup();
    let target = RouteTarget::Worker("alpha".into());
    let event = |seq| {
        json!({"source": format!("surface:{}", hex64('9')), "seq":seq,
        "kind":"metrics.cpu", "logical_time":10, "payload":{}, "correlation_id":"a".repeat(32)})
    };
    let mut service = RuntimeService::open(&wal, &setup, 512).unwrap();
    configure(&mut service);
    service.enqueue(event(1)).unwrap();
    assert_eq!(service.queued(), 0);
    drop(service);
    let mut service = RuntimeService::open(&wal, &setup, 512).unwrap();
    assert_eq!(
        service
            .mail_routing()
            .unwrap()
            .pending_local(&target)
            .unwrap()[0]
            .seq,
        1
    );
    assert!(service.consume_local(&target, 0, 2).is_err());
    assert_eq!(service.consume_local(&target, 0, 1).unwrap()[0].seq, 1);
    service.enqueue(event(2)).unwrap();
    drop(service);
    let mut service = RuntimeService::open(&wal, &setup, 512).unwrap();
    assert_eq!(service.mail_routing().unwrap().local_offset(&target), 1);
    assert!(service.consume_local(&target, 0, 1).is_err());
    assert_eq!(service.consume_local(&target, 1, 1).unwrap()[0].seq, 2);
    // Full mailbox refusal leaves the original durable arrival/state untouched.
    for seq in 3..3 + MAX_LOCAL_MAILBOX_DEPTH as u64 {
        service.enqueue(event(seq)).unwrap();
    }
    assert!(service.enqueue(event(999)).is_err());
    assert_eq!(service.queued(), 0);
    drop(service);
    let service = RuntimeService::open(&wal, &setup, 512).unwrap();
    assert_eq!(
        service
            .mail_routing()
            .unwrap()
            .queue_len_local(&target)
            .unwrap(),
        MAX_LOCAL_MAILBOX_DEPTH
    );
}

#[test]
fn failed_routing_update_publishes_no_partial_metadata() {
    use coglet_runtime::RuntimeService;
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("mail.wal");
    let setup = setup();
    let mut service = RuntimeService::open(&wal, &setup, 8).unwrap();
    let result: Result<(), String> = service.update_mail_routing(|r| {
        r.register_local_worker("discarded")?;
        Err("injected refusal".into())
    });
    assert!(result.is_err());
    assert!(service.mail_routing().is_none());
    drop(service);
    assert!(
        RuntimeService::open(&wal, &setup, 8)
            .unwrap()
            .mail_routing()
            .is_none()
    );
}
#[test]
fn fenced_attempt_recovery_preserves_worker_mail_and_offsets() {
    use coglet_runtime::{Engine, EngineReport, MockEngine, Runtime, RuntimeService, StepHost};
    struct Unknown;
    impl Engine for Unknown {
        fn execute(
            &mut self,
            _: &serde_json::Value,
            _: &mut StepHost,
        ) -> Result<EngineReport, String> {
            Err("outcome unknown".into())
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("mail.wal");
    let setup = setup();
    let target = RouteTarget::Worker("alpha".into());
    let mut service = RuntimeService::open(&wal, &setup, 16).unwrap();
    configure(&mut service);
    let ev = json!({"source": format!("surface:{}", hex64('9')), "seq":1,
        "kind":"metrics.cpu", "logical_time":10, "payload":{}, "correlation_id":"a".repeat(32)});
    service.enqueue(ev.clone()).unwrap();
    service.consume_local(&target, 0, 1).unwrap();
    let mut ev2 = ev;
    ev2["seq"] = json!(2);
    service.enqueue(ev2).unwrap();
    // The guest sees only the supervisor prefix; recovery must not rebuild or
    // discard worker custody from the guest journal's event list.
    service
        .enqueue(setup["inputs"]["events"][0].clone())
        .unwrap();
    assert!(service.run_next(&setup["inputs"], &mut Unknown).is_err());
    assert!(service.consume_local(&target, 1, 1).is_err());
    drop(service);
    let mut service = RuntimeService::open(&wal, &setup, 16).unwrap();
    let result = Runtime::from_fixture(&setup)
        .unwrap()
        .step(
            &setup["inputs"],
            &mut MockEngine::new(setup["guest_script"].clone()),
        )
        .unwrap();
    service.recover_attempt(&result["journal"]).unwrap();
    assert_eq!(service.queued(), 0);
    assert_eq!(service.mail_routing().unwrap().local_offset(&target), 1);
    assert_eq!(
        service
            .mail_routing()
            .unwrap()
            .pending_local(&target)
            .unwrap()[0]
            .seq,
        2
    );
    drop(service);
    let mut service = RuntimeService::open(&wal, &setup, 16).unwrap();
    assert_eq!(service.consume_local(&target, 1, 1).unwrap()[0].seq, 2);
}
#[test]
fn duplicate_hub_ack_keeps_newer_candidate() {
    let mut router = CogletMailRouter::new(format!("coglet:{}", hex64('3'))).unwrap();
    let a = router.hub_table_shadow().revision_sha256();
    let (_, b) = router
        .stage_hub_routing_replace(
            "receive {metrics, *} -> self; Msg -> self end",
            &"1".repeat(32),
            100,
            &"2".repeat(32),
        )
        .unwrap();
    router.ack_hub_routing(&a).unwrap();
    assert!(router.pending_hub_table().is_some());
    router.ack_hub_routing(&b).unwrap();
    assert_eq!(router.hub_table_shadow().revision_sha256(), b);
}

#[test]
fn worker_removal_refuses_pending_custody_and_fences_name_reuse() {
    use coglet_runtime::{RuntimeService, mail_routing::table_revision};
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("mail.wal");
    let setup = setup();
    let target = RouteTarget::Worker("alpha".into());
    let mut service = RuntimeService::open(&wal, &setup, 8).unwrap();
    configure(&mut service);
    let ev = json!({"source": format!("surface:{}", hex64('9')), "seq":1,
        "kind":"metrics.cpu", "logical_time":10, "payload":{}, "correlation_id":"a".repeat(32)});
    service.enqueue(ev.clone()).unwrap();
    assert!(
        service
            .update_mail_routing(|r| r.unregister_local_worker("alpha"))
            .is_err()
    );
    assert_eq!(
        service
            .mail_routing()
            .unwrap()
            .queue_len_local(&target)
            .unwrap(),
        1
    );
    service.consume_local(&target, 0, 1).unwrap();
    service
        .update_mail_routing(|r| r.unregister_local_worker("alpha"))
        .unwrap();
    drop(service);
    let mut service = RuntimeService::open(&wal, &setup, 8).unwrap();
    configure(&mut service);
    service.enqueue(ev).unwrap();
    assert!(service.consume_local(&target, 1, 1).is_err());
    assert_eq!(service.mail_routing().unwrap().local_offset(&target), 2);
    assert_eq!(service.consume_local(&target, 2, 1).unwrap().len(), 1);
    assert_eq!(
        table_revision(service.mail_routing().unwrap().supervisor_table()).len(),
        64
    );
}
