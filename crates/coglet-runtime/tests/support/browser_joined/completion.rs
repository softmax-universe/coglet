//! Joined completion, terminal publication and Face/report acknowledgement.
use super::*;
use admission::Admission;
use setup::Fixture;
use std::sync::MutexGuard;

/// Async probes are deferred until the caller retires the exact owners required
/// by the original recovery branch; synchronous controls never fall through.
pub(super) enum Completion {
    Finished,
    RestartOrigin {
        face: face::FaceOrigin,
        report: Value,
        admission: Admission,
    },
    RecoverFace {
        face: face::FaceOrigin,
        saved: Value,
        recover: bool,
        admission: Admission,
    },
    Continue(Admission),
}

pub(super) fn finish(
    fixture: &mut Fixture,
    admission: Admission,
    mut service: MutexGuard<'_, RuntimeService>,
    kept: Value,
    fault: Option<&Value>,
) -> Completion {
    let local = fixture.local;
    let face_mode = fixture.face_mode.as_str();
    let registration = &fixture.registration;
    let router = &fixture.router;
    let browser = &fixture.browser;
    let code = &fixture.code;
    let manifest = &fixture.manifest;
    let face_origin = &mut fixture.face_origin;
    let Admission {
        mut a,
        mut b,
        path_a,
        path_b,
        wa,
        wb,
        la,
        lb,
        request,
        route,
        input,
        origin_surface,
    } = admission;
    let id = request["request"].as_str().unwrap();
    receipt(&mut service, browser, &kept, 2, json!({}), 180);
    let complete = action(&step(&mut service, code, manifest, 190), "intent.complete");
    assert_eq!(complete["args"]["summary"], SUMMARY);
    // A fabricated string cannot substitute for the missing opaque join.
    assert!(
        b.work_browser_complete(&wb, &complete["args"], || Ok((
            clock(200),
            service
                .browser_work_readiness(registration, router, browser, id, 200)
                .map_err(|_| coglet_hub::Error::Denied)?
        )))
        .is_err()
    );
    let joined = service
        .browser_joined_evidence(registration, id, 200)
        .unwrap();
    let projection = serde_json::to_string(&joined).unwrap();
    assert!(!projection.contains("CANARY"));
    assert!(!projection.contains("https://"));
    faults::joined_writes(&mut b, &path_b, &wb, &joined);
    b.work_browser_retain_joined(WorkRole::Executor, &wb, &joined, &clock(200))
        .unwrap();
    a.work_browser_retain_joined(WorkRole::Origin, &wa, &joined, &clock(200))
        .unwrap();
    dispatch(
        &mut b,
        &wb,
        &mut service,
        registration,
        router,
        browser,
        id,
        &complete,
        200,
    );
    if fault.is_some_and(|c| c["phase"] == "adapter_complete") {
        adapter_completion::exercise(
            &mut b,
            &path_b,
            &wb,
            &mut service,
            registration,
            router,
            browser,
            &complete,
            fault.unwrap()["mode"].as_str().unwrap(),
        );
        return Completion::Finished;
    }
    if fault.is_some_and(|c| c["phase"] == "terminal_recheck") {
        let mut calls = 0;
        assert!(
            b.work_browser_complete(&wb, &complete["args"], || {
                calls += 1;
                if calls == 2 {
                    service.fence_browser_work(id).unwrap();
                }
                Ok((
                    clock(200),
                    service
                        .browser_work_readiness(registration, router, browser, id, 200)
                        .map_err(|_| coglet_hub::Error::Denied)?,
                ))
            })
            .is_err()
        );
        assert_eq!(
            calls, 2,
            "test must reach final post-persistence observation"
        );
        let db = rusqlite::Connection::open(&path_b).unwrap();
        let absent: bool = db.query_row("SELECT terminal IS NULL FROM work_router_items WHERE role='executor' AND request=?1",[id],|r|r.get(0)).unwrap();
        assert!(absent, "a final-writer fence rolls back staged success");
        return Completion::Finished;
    }
    faults::terminal_writes(&mut b, &path_b, &wb, &complete["args"], || {
        Ok((
            clock(200),
            service
                .browser_work_readiness(registration, router, browser, id, 200)
                .map_err(|_| coglet_hub::Error::Denied)?,
        ))
    });
    b.work_adapter_pin_epoch(&AdapterEpoch {
        surface: router.surface().to_owned(),
        role: WorkRole::Executor,
        coglet: wb.target.clone(),
        grant_epoch: 1,
        expires_us: 60_000_000,
        witness: WitnessPin::of(&wb),
    })
    .unwrap();
    let completion_act = json!({"grant_epoch":1,"action":complete});
    assert!(
        b.work_adapter_act(
            router.surface(),
            &wb,
            &completion_act,
            &AdapterNow {
                adapter_us: Some(200),
                work: clock(200)
            },
        )
        .is_err(),
        "ordinary legacy admission cannot bypass browser readiness even with joined receipts"
    );
    assert!(
        b.work_adapter_lookup(router.surface(), &completion_act)
            .unwrap()
            .is_none()
    );
    let completion_receipt = b
        .work_browser_adapter_complete(router.surface(), &wb, &completion_act, || {
            Ok((
                AdapterNow {
                    adapter_us: Some(200),
                    work: clock(200),
                },
                service
                    .browser_work_readiness(registration, router, browser, id, 200)
                    .map_err(|_| coglet_hub::Error::Denied)?,
            ))
        })
        .unwrap();
    assert!(completion_receipt.accepted && !completion_receipt.replayed);
    assert_eq!(completion_receipt.state.as_deref(), Some("terminal"));
    assert_eq!(
        completion_receipt.receipt["correlation_id"],
        complete["correlation_id"]
    );
    if local {
        // Each callback samples current runtime authority, including after
        // the injected final-observation fence; readiness is never cached.
        let observe = |runtime: &RuntimeService| {
            Ok((
                clock(205),
                runtime
                    .browser_work_readiness(registration, router, browser, id, 205)
                    .map_err(|_| coglet_hub::Error::Denied)?,
            ))
        };
        local_controls::report_storage(&mut a, &path_a, &wa, id, || observe(&service));
        if fault.is_some_and(|c| c["local_control"] == "report_fence") {
            let mut calls = 0;
            assert!(
                a.work_browser_local_report(&wa, id, || {
                    calls += 1;
                    if calls == 2 {
                        service.fence_browser_work(id).unwrap();
                    }
                    observe(&service)
                })
                .is_err()
            );
            assert_eq!(calls, 2);
            let db = rusqlite::Connection::open(&path_a).unwrap();
            let absent:bool=db.query_row("SELECT terminal IS NULL FROM work_router_items WHERE role='origin' AND request=?1",[id],|r|r.get(0)).unwrap();
            assert!(absent, "final runtime fence rolls back local terminal");
            return Completion::Finished;
        }
        assert!(
            a.work_browser_local_report(&wa, id, || observe(&service))
                .unwrap()
        );
        assert!(
            !a.work_browser_local_report(&wa, id, || observe(&service))
                .unwrap(),
            "historical report is audit-only"
        );
        assert_eq!(a.peering_inbox_len().unwrap(), 0);
    } else {
        // Same-process opaque import above is the only evidence bridge used here.
        // The ordinary peer report alone carries no snapshot or new evidence field.
        let report_route = json!({"method":"peer.route","correlation_id":"e".repeat(32),"household":la.household,
    "sender":la.remote_router,"receiver":la.local_router,"origin":la.executor,"target":la.origin,
    "actor":la.recv_actor,"capability":"intent.report","deadline":30_000_000,"payload":complete["args"]});
        let report_input = RouteAdmissionInput {
            mutual_enrollment: true,
            transport_peer_hub: la.remote_router.clone(),
            local_router_hub: la.local_router.clone(),
            authority_current: true,
            receiver_logical_now: Some(205),
            limits: PeeringLimits::default(),
        };
        assert_eq!(
            a.peering_admit_route(&report_input, &report_route).unwrap()["method"],
            "peer.accepted"
        );
        assert_eq!(
            a.work_router_ingest_inbox(true).unwrap(),
            Ingested::Report {
                request: id.into(),
                terminal: true
            }
        );
    }
    let report = a
        .work_browser_take_report(&wa, id, true, &clock(205), || {
            Ok((
                clock(205),
                service
                    .browser_work_readiness(registration, router, browser, id, 205)
                    .map_err(|_| coglet_hub::Error::Denied)?,
            ))
        })
        .unwrap();
    assert_eq!(report, complete["args"]);
    if let Some(mut face) = face_origin.take() {
        if face_mode == "restart-prepared" {
            drop(service);
            return Completion::RestartOrigin {
                face,
                report,
                admission: Admission {
                    a,
                    b,
                    path_a,
                    path_b,
                    wa,
                    wb,
                    la,
                    lb,
                    request,
                    route,
                    input,
                    origin_surface,
                },
            };
        }
        if face_mode == "generic-report" {
            face.check_unjoined_report(&report);
            assert!(!a.work_browser_report_acknowledged(id).unwrap());
            return Completion::Finished;
        }
        // lost-link deliberately drops the retained local report delivery;
        // it proves finite no-report failure, NOT a reliable socket channel.
        if matches!(face_mode, "timeout" | "queued-timeout" | "lost-link") {
            if face_mode == "queued-timeout" {
                let event = json!({"source":face.router.surface(),"kind":"intent.report","seq":1,"logical_time":207,"correlation_id":face.request_action["correlation_id"],"payload":report});
                a.work_browser_poll_report(
                    &wa,
                    id,
                    || {
                        Ok((
                            clock(207),
                            service
                                .browser_work_readiness(registration, router, browser, id, 207)
                                .map_err(|_| coglet_hub::Error::Denied)?,
                        ))
                    },
                    |_| {
                        face.shared
                            .lock()
                            .unwrap()
                            .admit_browser_report(&face.router, &event, 207)
                    },
                )
                .unwrap()
                .unwrap();
            }
            face.check_timeout(&report);
            assert!(!a.work_browser_report_acknowledged(id).unwrap());
            return Completion::Finished;
        }
        if face_mode.starts_with("delivery-report-") {
            face.check_delivery_fence(
                &report,
                &mut a,
                &wa,
                &service,
                registration,
                router,
                browser,
            );
            return Completion::Finished;
        }
        let saved = face.check_terminal(
            &report,
            &mut a,
            &wa,
            &path_a,
            &service,
            registration,
            router,
            browser,
            || {
                Ok((
                    clock(206),
                    service
                        .browser_work_readiness(registration, router, browser, id, 206)
                        .map_err(|_| coglet_hub::Error::Denied)?,
                ))
            },
        );
        drop(service);
        return Completion::RecoverFace {
            face,
            saved,
            recover: !matches!(face_mode, "denied-before-write" | "denied-after-deadline"),
            admission: Admission {
                a,
                b,
                path_a,
                path_b,
                wa,
                wb,
                la,
                lb,
                request,
                route,
                input,
                origin_surface,
            },
        };
    }
    if fault.is_some_and(|c| c["phase"] == "report_recheck") {
        let mut calls = 0;
        assert!(
            a.work_browser_poll_report(
                &wa,
                id,
                || {
                    calls += 1;
                    if calls == 2 {
                        service.fence_browser_work(id).unwrap();
                    }
                    Ok((
                        clock(206),
                        service
                            .browser_work_readiness(registration, router, browser, id, 206)
                            .map_err(|_| coglet_hub::Error::Denied)?,
                    ))
                },
                |_| panic!("disclosure fenced at final writer")
            )
            .is_err()
        );
        assert_eq!(calls, 2);
        let db = rusqlite::Connection::open(&path_a).unwrap();
        assert_eq!(
            faults::terminal(&db, "origin", id),
            report,
            "immutable receipt remains historical evidence only"
        );
        return Completion::Finished;
    }
    let competing = rusqlite::Connection::open(&path_a).unwrap();
    coglet_common::sqlite::busy_timeout(&competing, Duration::ZERO).unwrap();
    let published = a
        .work_browser_poll_report(
            &wa,
            id,
            || {
                let error = competing
                    .execute("UPDATE peering_kill_state SET killed=1 WHERE id=1", [])
                    .unwrap_err();
                assert_eq!(
                    error.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseBusy)
                );
                Ok((
                    clock(206),
                    service
                        .browser_work_readiness(registration, router, browser, id, 206)
                        .map_err(|_| coglet_hub::Error::Denied)?,
                ))
            },
            |body| {
                let error = competing
                    .execute("UPDATE peering_kill_state SET killed=1 WHERE id=1", [])
                    .unwrap_err();
                assert_eq!(
                    error.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseBusy)
                );
                cbor(body).unwrap()
            },
        )
        .unwrap();
    let published: Value = coglet_types::decode_profile(&published)
        .unwrap()
        .deserialized()
        .unwrap();
    assert_eq!(published["summary"], SUMMARY);
    assert!(!published.to_string().contains("CANARY"));
    // Generic public preparation (used by drive::dispatch) must refuse even
    // before Stop, because it owns no current joined runtime publication guard.
    assert!(
        b.work_router_begin_dispatch(
            WorkRole::Executor,
            id,
            coglet_hub::work_router::MsgKind::Report,
            true,
            Some(0),
            true,
            &clock(206)
        )
        .is_err()
    );
    let mut cancel = complete["args"].clone();
    cancel.as_object_mut().unwrap().remove("status");
    cancel.as_object_mut().unwrap().remove("summary");
    a.work_router_cancel(&wa, &cancel, &clock(207)).unwrap();
    assert!(
        a.work_browser_poll_report(
            &wa,
            id,
            || panic!("ordinary origin cancel must fence before observing runtime"),
            |_| panic!("cancelled success publication")
        )
        .is_err()
    );
    let cancel_plan = a
        .work_router_begin_dispatch(
            WorkRole::Origin,
            id,
            coglet_hub::work_router::MsgKind::Cancel,
            true,
            Some(0),
            true,
            &clock(207),
        )
        .unwrap()
        .unwrap();
    a.work_router_poll_dispatch(
        WorkRole::Origin,
        id,
        &cancel_plan,
        Some(0),
        || clock(207),
        || (),
    )
    .unwrap();
    let cancel_route = cancel_plan.route;
    assert_eq!(cancel_route["payload"], cancel);
    assert_eq!(
        b.peering_admit_route(&input, &cancel_route).unwrap()["method"],
        "peer.accepted"
    );
    assert_eq!(
        b.work_router_ingest_inbox(true).unwrap(),
        Ingested::Cancel(id.into())
    );
    assert!(
        b.work_browser_complete(&wb, &complete["args"], || Ok((
            clock(208),
            service
                .browser_work_readiness(registration, router, browser, id, 208)
                .map_err(|_| coglet_hub::Error::Denied)?
        )))
        .is_err(),
        "ordinary executor cancel fences terminal retry publication"
    );
    // A later local fence invalidates current readiness, not historical evidence.
    b.work_browser_fence_local(id, &mut service).unwrap();
    assert!(
        b.work_router_begin_dispatch(
            WorkRole::Executor,
            id,
            coglet_hub::work_router::MsgKind::Report,
            true,
            Some(0),
            true,
            &clock(210)
        )
        .is_err()
    );
    assert!(
        a.work_browser_poll_report(
            &wa,
            id,
            || Ok((
                clock(210),
                service
                    .browser_work_readiness(registration, router, browser, id, 210)
                    .map_err(|_| coglet_hub::Error::Denied)?
            )),
            |_| panic!("fenced report must never be published")
        )
        .is_err()
    );
    assert!(
        service
            .browser_work_readiness(registration, router, browser, id, 210)
            .is_err()
    );
    assert!(
        service
            .browser_joined_evidence(registration, id, 210)
            .is_ok()
    );
    // Retire the synchronous runtime guard before async registration sampling.
    drop(service);
    Completion::Continue(Admission {
        a,
        b,
        path_a,
        path_b,
        wa,
        wb,
        la,
        lb,
        request,
        route,
        input,
        origin_surface,
    })
}
