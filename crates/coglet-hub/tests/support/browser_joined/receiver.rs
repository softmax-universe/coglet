//! Runtime readiness, retained assignment delivery and receiver acknowledgement.
use super::*;
use admission::Admission;
use coglet_runtime::browser_work::BrowserAssignmentReceipt;
use setup::Fixture;
use std::sync::MutexGuard;

/// Retain the same guard throughout receiver admission and ordinary execution.
/// Returning None stops the entire case, never just an individual control.
pub(super) fn receive<'a>(
    fixture: &mut Fixture,
    admission: &mut Admission,
    mut service: MutexGuard<'a, RuntimeService>,
    fault: Option<&Value>,
) -> Option<(MutexGuard<'a, RuntimeService>, BrowserAssignmentReceipt)> {
    let env = &fixture.env;
    let local = fixture.local;
    let seed = fixture.seed;
    let face_mode = fixture.face_mode.as_str();
    let pin = &fixture.pin;
    let registration = &fixture.registration;
    let router = &fixture.router;
    let browser = &fixture.browser;
    let changed_registrations = &fixture.changed_registrations;
    let omitted = fixture.omitted.as_deref();
    let face_origin = &mut fixture.face_origin;
    let owner = &fixture.owner;
    let source = &fixture.source;
    let patch_tip = &fixture.patch_tip;
    let Admission {
        a,
        b,
        path_a,
        path_b,
        wa,
        wb,
        la,
        origin_surface,
        request,
        ..
    } = admission;
    let path_a = path_a.as_path();
    let path_b = path_b.as_path();
    let wa = &*wa;
    let wb = &*wb;
    let la = &*la;
    let origin_surface = origin_surface.as_str();
    let request = &*request;
    let id = request["request"].as_str().unwrap();
    let correlation = face_origin
        .as_ref()
        .map_or(id, |f| f.request_action["correlation_id"].as_str().unwrap());
    service.managed_start().unwrap();
    service.install_browser_work_boundary(registration).unwrap();
    for changed in changed_registrations {
        assert!(
            service
                .browser_execution_readiness(changed, router, browser, 120)
                .is_err(),
            "a real installed principal/artifact does not permit an inexact adapter/catalog/generation binding"
        );
    }
    assert!(
        b.work_router_assign_for(wb, id, true, &clock(120)).is_err(),
        "generic assignment cannot bypass runtime readiness"
    );
    if omitted.is_some() {
        assert!(
            service
                .browser_execution_readiness(registration, router, browser, 120)
                .is_err(),
            "each operation needs its own grant"
        );
        assert!(
            b.work_browser_assign_for(wb, id, true, || Ok((
                clock(120),
                service
                    .browser_execution_readiness(registration, router, browser, 120)
                    .map_err(|_| coglet_hub::Error::Denied)?
            )))
            .is_err()
        );
        assert!(service.browser_assignment_receipt(id).is_err());
        assert_eq!(
            b.work_router_state(WorkRole::Executor, id)
                .unwrap()
                .as_deref(),
            Some("claimed")
        );
        if face_mode == "missing-grant" {
            drop(service);
            face_origin
                .as_mut()
                .unwrap()
                .check_admission_failure("permission_denied");
        }
        return None;
    }
    if local
        && let Some(control) = fault.and_then(|c| c["local_control"].as_str())
        && matches!(control, "origin_revoke" | "executor_revoke" | "cancel")
    {
        if control == "cancel" {
            // No runtime assignment was admitted yet, so there is
            // no browser publication to retire. This control proves
            // the ordinary cancel prevents later assignment only.
            assert!(service.browser_assignment_receipt(id).is_err());
            let mut cancel = request.clone();
            for key in ["kind", "app", "text"] {
                cancel.as_object_mut().unwrap().remove(key);
            }
            let cancel_act = json!({"grant_epoch":1,"action":{"id":"ed".repeat(16),
                        "coglet":owner,"capability":"intent.cancel","args":cancel,
                        "deadline":30_000_000,"correlation_id":correlation}});
            assert!(
                a.work_adapter_act(
                    origin_surface,
                    wa,
                    &cancel_act,
                    &AdapterNow {
                        adapter_us: Some(120),
                        work: clock(120)
                    }
                )
                .unwrap()
                .accepted
            );
            assert!(a.work_router_cancel_flag(WorkRole::Origin, id).unwrap());
            assert!(b.work_router_cancel_flag(WorkRole::Executor, id).unwrap());
        } else {
            // Authority removal uses a separate actual SQLite
            // connection. No cached startup registration is a lease.
            let db = rusqlite::Connection::open(path_a).unwrap();
            let target = if control == "origin_revoke" {
                &wa.target
            } else {
                &wb.target
            };
            assert_eq!(
                db.execute(
                    "DELETE FROM proto_grants WHERE peer=?1 AND target=?2 AND method=?3",
                    rusqlite::params![
                        wa.hub.to_string(),
                        target,
                        if control == "origin_revoke" {
                            "hub.inbox"
                        } else {
                            "hub.start"
                        }
                    ]
                )
                .unwrap(),
                1
            );
            if control == "executor_revoke" {
                // A failing local pair is NOT global Witness policy.
                let remote = WorkLink {
                    remote_router: format!("hub:{}", key(seed, 10).public()),
                    executor: format!("coglet:{}", key(seed, 11).public()),
                    ..la.clone()
                };
                a.work_router_pin_link(&remote).unwrap();
                let mut unrelated = request.clone();
                unrelated["request"] = json!("ef".repeat(16));
                unrelated["executor"] = json!(remote.executor);
                unrelated["kind"] = json!("ask");
                unrelated.as_object_mut().unwrap().remove("app");
                a.work_router_admit_request(wa, &unrelated, &clock(120))
                    .unwrap();
                let mut unrelated_cancel = unrelated;
                for key in ["kind", "text"] {
                    unrelated_cancel.as_object_mut().unwrap().remove(key);
                }
                a.work_router_cancel(wa, &unrelated_cancel, &clock(120))
                    .unwrap();
            }
        }
        assert!(
            b.work_browser_assign_for(wb, id, true, || Ok((
                clock(120),
                service
                    .browser_execution_readiness(registration, router, browser, 120)
                    .map_err(|_| coglet_hub::Error::Denied)?
            )))
            .is_err()
        );
        assert!(service.browser_assignment_receipt(id).is_err());
        return None;
    }
    let assigned = b
        .work_browser_assign_for(wb, id, true, || {
            Ok((
                clock(120),
                service
                    .browser_execution_readiness(registration, router, browser, 120)
                    .map_err(|_| coglet_hub::Error::Denied)?,
            ))
        })
        .unwrap();
    let epoch_pin = AdapterEpoch {
        surface: source.clone(),
        role: WorkRole::Executor,
        coglet: env.coglet.clone(),
        grant_epoch: 1,
        expires_us: 60_000_000,
        witness: WitnessPin::of(wb),
    };
    let delivery_case = fault.is_some_and(|f| {
        f["phase"]
            .as_str()
            .is_some_and(|p| p.starts_with("delivery_"))
    });
    let event = if fault.is_none() || delivery_case {
        b.work_adapter_pin_epoch(&epoch_pin).unwrap();
        let now = AdapterNow {
            adapter_us: Some(120),
            work: clock(120),
        };
        let db = rusqlite::Connection::open(path_b).unwrap();
        if fault.is_some_and(|f| f["phase"] == "delivery_storage") {
            for table in ["work_browser_deliveries", "audit"] {
                db.execute_batch(&format!("CREATE TRIGGER suppress_delivery BEFORE INSERT ON {table} BEGIN SELECT RAISE(IGNORE); END;")).unwrap();
                assert!(
                    b.work_browser_retain_delivery(WorkRole::Executor, wb, id, router, &now)
                        .is_err()
                );
                assert!(
                    b.work_browser_delivery(WorkRole::Executor, id)
                        .unwrap()
                        .is_none()
                );
                let seq: i64 = db
                    .query_row(
                        "SELECT source_seq FROM work_adapter_surfaces WHERE surface=?1",
                        [source],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(seq, 0, "failed custody must roll back the sequence");
                assert!(service.browser_assignment_receipt(id).is_err());
                db.execute_batch("DROP TRIGGER suppress_delivery").unwrap();
            }
        }
        let event = b
            .work_browser_retain_delivery(WorkRole::Executor, wb, id, router, &now)
            .unwrap();
        assert_eq!(event["payload"], assigned);
        assert_eq!(event["correlation_id"], correlation);
        assert_eq!(event["seq"], 1);
        assert_eq!(
            b.work_browser_retain_delivery(WorkRole::Executor, wb, id, router, &now)
                .unwrap(),
            event
        );
        let next = b.work_adapter_reserve_seq(source, 1).unwrap();
        assert_eq!(next, 2, "identical retain cannot consume another sequence");
        *b = Store::open(path_b).unwrap();
        assert_eq!(
            b.work_browser_delivery(WorkRole::Executor, id)
                .unwrap()
                .unwrap(),
            event
        );
        event
    } else {
        json!({"source":source,"kind":"intent.assign","seq":1,"logical_time":120,"payload":assigned,"correlation_id":correlation})
    };
    assert!(
        service.browser_assignment_receipt(id).is_err(),
        "sender assignment transition is not a receiver acknowledgement"
    );
    if fault.is_none() {
        for field in ["owner", "executor", "turn", "call", "epoch", "deadline"] {
            let mut wrong = event.clone();
            wrong["payload"][field] = match field {
                "owner" => json!(env.coglet),
                "executor" => json!(owner),
                "epoch" => json!(0),
                "deadline" => json!(119),
                _ => json!("0".repeat(32)),
            };
            // turn/call are source-owned tuple choices; use the same Store
            // assignment but a conflicting retry AFTER the positive control.
            if !matches!(field, "turn" | "call") {
                assert!(
                    service
                        .admit_browser_work(registration, router, browser, &wrong, 120)
                        .is_err()
                );
                assert!(service.browser_assignment_receipt(id).is_err());
            }
        }
        let mut wrong_source = event.clone();
        wrong_source["source"] = json!(pin.browser_adapter);
        assert!(
            service
                .admit_browser_work(registration, router, browser, &wrong_source, 120)
                .is_err()
        );
    }
    // Independent explicit fixture consent; installation/config grants none.
    service
        .provision_browser_private_execution(registration, router, browser, &event, 120)
        .unwrap();
    if delivery_case {
        let phase = fault.unwrap()["phase"].as_str().unwrap();
        eprintln!("retained receiver delivery control: {phase}");
        if phase == "delivery_epoch" {
            b.work_adapter_pin_epoch(&AdapterEpoch {
                grant_epoch: 2,
                ..epoch_pin.clone()
            })
            .unwrap();
        }
        let receiver = (&*service as *const RuntimeService) as usize;
        let mut observations = 0;
        let attempt = b.work_browser_deliver_assignment_current(
            wb,
            id,
            registration,
            &mut service,
            router,
            browser,
            |actual| {
                assert_eq!(
                    (actual as *const RuntimeService) as usize,
                    receiver,
                    "fresh observer receives the actual borrowed receiver"
                );
                observations += 1;
                AdapterNow {
                    adapter_us: Some(if phase == "delivery_expiry" {
                        60_000_000
                    } else {
                        120
                    }),
                    // The event was already retained above: first sample is
                    // receiver preflight, SECOND is the final entry sample.
                    work: clock(
                        if phase == "delivery_receiver_expiry" && observations >= 2 {
                            request["deadline"].as_u64().unwrap()
                        } else {
                            120
                        },
                    ),
                }
            },
        );
        if matches!(
            phase,
            "delivery_epoch" | "delivery_expiry" | "delivery_receiver_expiry"
        ) {
            assert!(attempt.is_err());
            assert!(
                service.browser_assignment_receipt(id).is_err(),
                "current delivery epoch/expiry checked at receiver entry"
            );
            return None;
        }
        let receipt = attempt.unwrap();
        let encoded = serde_json::to_value(&receipt).unwrap();
        b.work_adapter_pin_epoch(&AdapterEpoch {
            grant_epoch: 2,
            ..epoch_pin
        })
        .unwrap();
        service.revoke_browser_private_execution(id).unwrap();
        // The retained original receipt, not current execution, resolves an
        // ack retry. This branch must not try to admit a fenced event again.
        let recovered = b
            .work_browser_deliver_assignment(
                wb,
                id,
                registration,
                &mut service,
                router,
                browser,
                || AdapterNow {
                    adapter_us: None,
                    work: clock(121),
                },
            )
            .unwrap();
        assert_eq!(serde_json::to_value(recovered).unwrap(), encoded);
        assert_eq!(
            b.work_browser_delivery(WorkRole::Executor, id)
                .unwrap()
                .unwrap(),
            event
        );
        return None;
    }
    if fault.is_some_and(|c| c["phase"] == "receiver_clock") {
        let db = rusqlite::Connection::open(path_b).unwrap();
        let suppressed = fault.unwrap()["suppressed"] == true;
        if suppressed {
            db.execute_batch("CREATE TRIGGER suppress_join_ack BEFORE INSERT ON work_browser_assignment_acks BEGIN SELECT RAISE(IGNORE); END;").unwrap();
        }
        let mut samples = 0;
        assert!(
            b.work_browser_receive_assignment(
                wb,
                registration,
                &mut service,
                router,
                browser,
                &event,
                || {
                    samples += 1;
                    WorkClock {
                        unix_s: Some(if samples == 3 && !suppressed {
                            T0
                        } else {
                            T0 + 1
                        }),
                        logical_us: Some(120),
                    }
                },
            )
            .is_err()
        );
        assert_eq!(samples, 3);
        assert!(service.browser_assignment_receipt(id).is_ok());
        assert!(!b.work_browser_assignment_acknowledged(id).unwrap());
        if suppressed {
            db.execute_batch("DROP TRIGGER suppress_join_ack").unwrap();
        }
        // Actual receiver admission must retain the larger authorization
        // clock even when sender ack was lost or its sample rolled back.
        *b = Store::open(path_b).unwrap();
        assert!(
            b.work_browser_reconcile_assignment_receiver(wb, &service, id, &clock(120))
                .is_err()
        );
        b.work_browser_reconcile_assignment_receiver(
            wb,
            &service,
            id,
            &WorkClock {
                unix_s: Some(T0 + 1),
                logical_us: Some(120),
            },
        )
        .unwrap();
        assert!(b.work_browser_assignment_acknowledged(id).unwrap());
        return None;
    }
    if fault.is_none() {
        // Production local receiver join: an acknowledgement storage fault
        // cannot erase actual receiver admission or authorize redispatch.
        let ack_db = rusqlite::Connection::open(path_b).unwrap();
        ack_db.execute_batch("CREATE TRIGGER suppress_join_ack BEFORE INSERT ON work_browser_assignment_acks BEGIN SELECT RAISE(IGNORE); END;").unwrap();
        assert!(
            b.work_browser_deliver_assignment(
                wb,
                id,
                registration,
                &mut service,
                router,
                browser,
                || AdapterNow {
                    adapter_us: Some(120),
                    work: clock(120)
                },
            )
            .is_err()
        );
        assert!(service.browser_assignment_receipt(id).is_ok());
        assert!(!b.work_browser_assignment_acknowledged(id).unwrap());
        ack_db
            .execute_batch("DROP TRIGGER suppress_join_ack")
            .unwrap();
    } else {
        service
            .admit_browser_work(registration, router, browser, &event, 120)
            .unwrap();
    }
    let ack = service.browser_assignment_receipt(id).unwrap();
    assert_eq!(ack.binding(), pin);
    assert_eq!(ack.event_sha256(), digest(&cbor(&event).unwrap()));
    assert_eq!(ack.request_digest(), digest(&cbor(request).unwrap()));
    assert_eq!(ack.correlation(), correlation);
    assert_eq!(ack.source(), source);
    assert_eq!(ack.grant_epoch(), 1);
    assert_eq!(ack.revision(), patch_tip.as_str());
    assert_eq!(ack.tuple().as_object().unwrap().len(), 7);
    for field in [
        "request", "owner", "executor", "turn", "call", "epoch", "deadline",
    ] {
        assert_eq!(ack.tuple()[field], request[field]);
    }
    assert!(!serde_json::to_string(&ack).unwrap().contains("https://"));
    assert!(!b.work_browser_assignment_acknowledged(id).unwrap());
    let ack_db = rusqlite::Connection::open(path_b).unwrap();
    for target in ["work_browser_assignment_acks", "audit"] {
        ack_db.execute_batch(&format!("CREATE TRIGGER suppress_receiver_ack BEFORE INSERT ON {target} BEGIN SELECT RAISE(IGNORE); END;")).unwrap();
        assert!(
            b.work_browser_ack_assignment(wb, &ack, &clock(120))
                .is_err(),
            "suppressed {target} write is not a receiver ack"
        );
        assert!(
            !b.work_browser_assignment_acknowledged(id).unwrap(),
            "ack/audit must roll back together"
        );
        ack_db
            .execute_batch("DROP TRIGGER suppress_receiver_ack")
            .unwrap();
    }
    b.work_browser_reconcile_assignment_receiver(wb, &service, id, &clock(120))
        .unwrap();
    assert!(b.work_browser_assignment_acknowledged(id).unwrap());
    *b = Store::open(path_b).unwrap();
    assert!(
        b.work_browser_assignment_acknowledged(id).unwrap(),
        "sender acknowledgement survives restart"
    );
    b.work_browser_ack_assignment(wb, &ack, &clock(120))
        .unwrap();
    if fault.is_none() {
        let recovered = b
            .work_browser_receive_assignment(
                wb,
                registration,
                &mut service,
                router,
                browser,
                &event,
                || clock(120),
            )
            .unwrap();
        assert_eq!(recovered.event_sha256(), ack.event_sha256());
        let mut replacement_event = event.clone();
        replacement_event["seq"] = json!(2);
        assert!(
            b.work_browser_receive_assignment(
                wb,
                registration,
                &mut service,
                router,
                browser,
                &replacement_event,
                || clock(120),
            )
            .is_err()
        );
    }
    service
        .admit_browser_work(registration, router, browser, &event, 121)
        .unwrap();
    for field in ["turn", "call", "epoch", "deadline"] {
        let mut wrong = event.clone();
        wrong["payload"][field] = match field {
            "epoch" => json!(2),
            "deadline" => json!(29_000_000),
            _ => json!("0".repeat(32)),
        };
        assert!(
            service
                .admit_browser_work(registration, router, browser, &wrong, 122)
                .is_err(),
            "original-ID reuse with changed {field}"
        );
    }
    let mut conflicting = event.clone();
    conflicting["payload"]["text"] = json!("open https://example.com/other");
    assert!(
        service
            .admit_browser_work(registration, router, browser, &conflicting, 122)
            .is_err()
    );
    Some((service, ack))
}
