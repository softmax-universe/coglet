//! Deterministic native-clock faults + real encrypted calibration. Mock origin
//! guest here; actual WAMR original emission/Store ingress is exercised by hub.
use super::*;
#[cfg(feature = "native-engine")]
#[path = "work_native_join_tests.rs"]
mod native_join;
use coglet_types::work_clock::PROJECTION_PATH;
fn source() -> String {
    format!("surface:{}", "d".repeat(64))
}
fn event(p: &Pair, seq: u64) -> Value {
    json!({"source":source(),"kind":"intent.assign","seq":seq,
        "logical_time":p.runtime.lock().unwrap().watched_clock_observation().unwrap().logical_us(),
        "correlation_id":p.f.action["correlation_id"],"payload":p.f.action["args"]})
}
fn router(p: &Pair) -> crate::SurfaceSession {
    let target = p.f.action["args"]["executor"].as_str().unwrap();
    let now = p
        .runtime
        .lock()
        .unwrap()
        .watched_clock_observation()
        .unwrap()
        .logical_us();
    let session = crate::surface::work_admission_test_session(&source(), target, now);
    p.runtime
        .lock()
        .unwrap()
        .state
        .surface_epochs
        .insert(source(), 1);
    session
}
fn snapshot(p: &Pair) -> Value {
    serde_json::to_value(&p.runtime.lock().unwrap().state).unwrap()
}
fn append_origin(p: &mut Pair) {
    p.f.clock.store(2_000_100, Ordering::SeqCst);
    let time = p.f.service.lock().unwrap().supervised_now().unwrap();
    p.f.action["id"] = json!("6".repeat(32));
    p.f.action["args"]["request"] = json!("7".repeat(32));
    p.f.action["args"]["call"] = json!("8".repeat(32));
    p.f.action["args"]["deadline"] = json!(time + 1_000_000);
    p.f.action["deadline"] = json!(time + 1_000_000);
    p.f.action["correlation_id"] = json!("9".repeat(32));
    p.f.setup["inputs"]["logical_time"] = json!(time);
    p.f.setup["inputs"]["events"][0]["seq"] = json!(2);
    p.f.setup["inputs"]["events"][0]["logical_time"] = json!(time);
    p.f.setup["guest_script"]["calls"][0]["argument"] = p.f.action.clone();
    p.f.emit();
}
#[tokio::test]
async fn work_admission_overlapping_distinct_request_cannot_replace_queued_owner() {
    let mut p = Pair::new(378_159_776_647, 105_118_250_710, None).await;
    p.enroll().await;
    p.f.emit();
    let session = router(&p);
    let a = p.calibrate("a").await.unwrap();
    let first = event(&p, 1);
    p.runtime
        .lock()
        .unwrap()
        .admit_calibrated_work(&session, &p.session, &first, a.clone(), &|| Ok(()))
        .unwrap();
    append_origin(&mut p);
    let b = p.calibrate("b").await.unwrap();
    let second = event(&p, 2);
    let before = snapshot(&p);
    {
        let mut runtime = p.runtime.lock().unwrap();
        assert!(
            runtime
                .admit_calibrated_work(&session, &p.session, &second, b, &|| panic!(
                    "overlap WAL write"
                ))
                .is_err()
        );
        assert_eq!(runtime.active_work_request.as_deref(), Some(a.request()));
        assert_eq!(serde_json::to_value(&runtime.state).unwrap(), before);
        #[cfg(feature = "native-engine")]
        {
            runtime.detached_execution = true;
            assert!(runtime.check_calibrated_work_slot().is_err());
        }
    }
    p.close().await;
}
#[tokio::test]
async fn work_admission_atomic_successors_do_not_renew_expired_original_and_restart_refuses() {
    for (origin, executor) in [
        (378_159_776_647, 105_118_250_710),
        (105_118_250_710, 378_159_776_647),
    ] {
        let mut p = Pair::new(origin, executor, None).await;
        p.enroll().await;
        p.f.emit();
        let session = router(&p);
        let a = p.calibrate("a").await.unwrap();
        let first = event(&p, 1);
        let before = std::fs::read(p.f.dir.path().join("executor")).unwrap();
        p.runtime
            .lock()
            .unwrap()
            .admit_calibrated_work(&session, &p.session, &first, a.clone(), &|| Ok(()))
            .unwrap();
        let saved_a = snapshot(&p)["work_admissions"][a.request()].clone();

        // Inspect typed state directly; serialization layout is not the file API.
        let projection = {
            let runtime = p.runtime.lock().unwrap();
            let staged = runtime.state.staged_boundary.as_ref().unwrap();
            let rows = coglet_types::work_clock::RequestClocks::decode(
                &hex::decode(&staged.runtime.files.files()[PROJECTION_PATH]).unwrap(),
            )
            .unwrap();
            assert_eq!(rows.requests[a.request()].body, first["payload"]);
            assert_eq!(
                rows.requests[a.request()].correlation,
                first["correlation_id"]
            );
            assert!(runtime.state.router.entries().any(|(_, e)| e == &first));
            assert_eq!(runtime.state.surface_sequences[&source()].0, 1);
            rows.requests[a.request()].clone()
        };

        assert!(
            std::fs::read(p.f.dir.path().join("executor"))
                .unwrap()
                .starts_with(&before)
        );
        p.clock.store(1_000_100, Ordering::SeqCst);
        assert!(
            p.runtime
                .lock()
                .unwrap()
                .check_calibrated_work(a.request())
                .is_err()
        );
        assert!(
            p.runtime
                .lock()
                .unwrap()
                .admit_calibrated_work(&session, &p.session, &first, a.clone(), &|| Ok(()))
                .is_err()
        );
        p.clock.store(2_000_100, Ordering::SeqCst);
        append_origin(&mut p);
        let b = p.calibrate("b").await.unwrap();
        let second = event(&p, 2);
        p.runtime
            .lock()
            .unwrap()
            .admit_calibrated_work(&session, &p.session, &second, b.clone(), &|| Ok(()))
            .unwrap();
        let mut fenced_a = saved_a.clone();
        fenced_a["fenced"] = json!(true);
        assert_eq!(snapshot(&p)["work_admissions"][a.request()], fenced_a);
        assert_eq!(p.runtime.lock().unwrap().state.router.len(), 1);
        {
            let runtime = p.runtime.lock().unwrap();
            runtime.check_calibrated_work(b.request()).unwrap();
            assert!(runtime.check_calibrated_work(a.request()).is_err());
            let staged = runtime.state.staged_boundary.as_ref().unwrap();
            let rows = coglet_types::work_clock::RequestClocks::decode(
                &hex::decode(&staged.runtime.files.files()[PROJECTION_PATH]).unwrap(),
            )
            .unwrap();
            assert_eq!(rows.requests.len(), 2);
            assert_eq!(rows.requests[a.request()], projection);
        }
        // Live evidence cannot fill a missing or changed independently retained
        // row. Fault only the disposable in-memory projection, then restore it.
        {
            let mut runtime = p.runtime.lock().unwrap();
            let original = runtime
                .state
                .staged_boundary
                .as_ref()
                .unwrap()
                .runtime
                .files
                .clone();
            for missing in [true, false] {
                let mut files = original.files().clone();
                if missing {
                    files.remove(PROJECTION_PATH);
                } else {
                    let mut rows: Value =
                        serde_json::from_slice(&hex::decode(&files[PROJECTION_PATH]).unwrap())
                            .unwrap();
                    rows["requests"][b.request()]["mapping"]["origin_sample"] =
                        json!(b.deadline().mapping.origin_sample + 1);
                    files.insert(
                        PROJECTION_PATH.into(),
                        hex::encode(serde_json::to_vec(&rows).unwrap()),
                    );
                }
                runtime
                    .state
                    .staged_boundary
                    .as_mut()
                    .unwrap()
                    .runtime
                    .files = crate::Snapshot::new(files).unwrap();
                assert!(runtime.check_calibrated_work(b.request()).is_err());
            }
            runtime
                .state
                .staged_boundary
                .as_mut()
                .unwrap()
                .runtime
                .files = original;
            runtime.check_calibrated_work(b.request()).unwrap();
        }
        // Same WAL reopen preserves queue/projections/admission, not live evidence.
        p.source = RuntimeClockSource::bind(p.f.service.clone()).unwrap();
        let old = std::mem::replace(&mut p.runtime, p.f.service.clone());
        let task = p.tasks.remove(0);
        task.abort();
        let _ = task.await;
        drop(old);
        let mut reopened = RuntimeService::open_with_catalog(
            &p.f.dir.path().join("executor"),
            &p.setup,
            128,
            p.f.catalog.clone(),
        )
        .unwrap();
        reopened.test_clock_sample =
            Some(Arc::new(|| Ok(("executor-work-boot".into(), 2_000_100))));
        assert!(reopened.check_calibrated_work(a.request()).is_err());
        assert!(reopened.check_calibrated_work(b.request()).is_err());
        assert!(
            reopened
                .admit_calibrated_work(&session, &p.session, &second, b, &|| Ok(()))
                .is_err()
        );
        drop(reopened);
        p.close().await;
    }
}
fn inbox_request(p: &Pair, assignment: &Value) -> Value {
    json!({"method":"hub.inbox","actor":format!("hub:{}", "f".repeat(64)),
        "target":p.f.action["args"]["executor"],"ticket":null,
        "correlation_id":"f".repeat(32),"params":{"actor":format!("hub:{}", "f".repeat(64)),"ticket":null,"message":{
        "id":"e".repeat(32),"sender":assignment["source"],"event":assignment}}})
}
#[tokio::test]
async fn work_admission_refuses_previously_staged_inbox_without_wal_or_projection_change() {
    let p = Pair::new(378_159_776_647, 105_118_250_710, None).await;
    p.enroll().await;
    p.f.emit();
    let session = router(&p);
    let evidence = p.calibrate("a").await.unwrap();
    let assignment = event(&p, 1);
    {
        let mut runtime = p.runtime.lock().unwrap();
        let mut next = runtime.state.clone();
        RuntimeService::receiver_stage(&mut next, &inbox_request(&p, &assignment)).unwrap();
        runtime
            .store
            .commit(&serde_json::to_value(&next).unwrap(), None)
            .unwrap();
        runtime.state = next;
        assert!(
            !runtime
                .state
                .runtime
                .files
                .files()
                .contains_key("/data/inbox.jsonl")
        );
        let state = serde_json::to_value(&runtime.state).unwrap();
        let wal = std::fs::read(p.f.dir.path().join("executor")).unwrap();
        assert!(
            runtime
                .admit_calibrated_work(&session, &p.session, &assignment, evidence, &|| Ok(()))
                .unwrap_err()
                .contains("previously delivered")
        );
        assert_eq!(serde_json::to_value(&runtime.state).unwrap(), state);
        assert_eq!(std::fs::read(p.f.dir.path().join("executor")).unwrap(), wal);
    }
    p.close().await;
}
#[tokio::test]
async fn work_admission_refuses_uncalibrated_surface_and_inbox_duplicates_by_request() {
    let p = Pair::new(105_118_250_710, 378_159_776_647, None).await;
    p.enroll().await;
    p.f.emit();
    let session = router(&p);
    let evidence = p.calibrate("a").await.unwrap();
    let assignment = event(&p, 1);
    {
        let mut runtime = p.runtime.lock().unwrap();
        runtime
            .admit_calibrated_work(&session, &p.session, &assignment, evidence.clone(), &|| {
                Ok(())
            })
            .unwrap();
        let state = serde_json::to_value(&runtime.state).unwrap();
        let wal = std::fs::read(p.f.dir.path().join("executor")).unwrap();
        for mutate in [false, true] {
            let mut duplicate = assignment.clone();
            duplicate["seq"] = json!(2);
            if mutate {
                duplicate["payload"]["deadline"] = json!(1);
                duplicate["payload"]["call"] = json!("f".repeat(32));
                duplicate["correlation_id"] = json!("e".repeat(32));
            }
            assert!(
                runtime
                    .record_surface_event(
                        &session,
                        &duplicate,
                        duplicate["logical_time"].as_u64().unwrap()
                    )
                    .is_err()
            );
            let mut next = runtime.state.clone();
            assert!(
                RuntimeService::receiver_stage(&mut next, &inbox_request(&p, &duplicate)).is_err()
            );
            assert_eq!(serde_json::to_value(next).unwrap(), state);
            assert_eq!(serde_json::to_value(&runtime.state).unwrap(), state);
            assert_eq!(std::fs::read(p.f.dir.path().join("executor")).unwrap(), wal);
        }
        runtime.check_calibrated_work(evidence.request()).unwrap();
    }
    p.close().await;
}
#[tokio::test]
async fn work_admission_original_surface_connection_kill_disconnect_drop_and_purge_fence() {
    for mode in ["kill", "disconnect", "drop", "purge"] {
        let p = Pair::new(378_159_776_647, 105_118_250_710, None).await;
        p.enroll().await;
        p.f.emit();
        let mut session = crate::surface::work_admission_test_attach(router(&p), p.runtime.clone());
        let evidence = p.calibrate("a").await.unwrap();
        let assignment = event(&p, 1);
        p.runtime
            .lock()
            .unwrap()
            .admit_calibrated_work(&session, &p.session, &assignment, evidence.clone(), &|| {
                Ok(())
            })
            .unwrap();
        p.runtime
            .lock()
            .unwrap()
            .check_calibrated_work(evidence.request())
            .unwrap();
        match mode {
            "kill" => assert_eq!(
                session.send(
                    &crate::cbor(&json!({"type":"kill",
                "body":{"reason":"test","correlation_id":"f".repeat(32)}}))
                    .unwrap(),
                    assignment["logical_time"].as_u64().unwrap()
                ),
                0
            ),
            "disconnect" => session.disconnect(),
            "purge" => p
                .runtime
                .lock()
                .unwrap()
                .purge_surface_events(&source(), 1)
                .unwrap(),
            _ => drop(session),
        }
        assert!(
            p.runtime
                .lock()
                .unwrap()
                .check_calibrated_work(evidence.request())
                .is_err(),
            "{mode}"
        );
        // A new live connection with the SAME source/epoch cannot revive A.
        let replacement = router(&p);
        {
            let mut runtime = p.runtime.lock().unwrap();
            assert!(
                runtime.check_calibrated_work(evidence.request()).is_err(),
                "{mode} reconnect"
            );
            assert!(
                runtime
                    .admit_calibrated_work(
                        &replacement,
                        &p.session,
                        &assignment,
                        evidence.clone(),
                        &|| Ok(())
                    )
                    .is_err()
            );
            if mode == "kill" || mode == "purge" {
                assert_eq!(
                    serde_json::to_value(&runtime.state).unwrap()["work_admissions"]
                        [evidence.request()]["fenced"],
                    true
                );
                assert!(
                    !runtime
                        .live_work_admissions
                        .contains_key(evidence.request())
                );
            }
        }
        p.close().await;
    }
}
#[tokio::test]
async fn work_admission_precommit_current_peer_mapping_expiry_and_authority_faults_are_atomic() {
    let p = Pair::new(378_159_776_647, 105_118_250_710, None).await;
    p.enroll().await;
    p.f.emit();
    let session = router(&p);
    let a = p.calibrate("a").await.unwrap();
    let first = event(&p, 1);
    let before = std::fs::read(p.f.dir.path().join("executor")).unwrap();
    let state = snapshot(&p);
    assert!(
        p.runtime
            .lock()
            .unwrap()
            .admit_calibrated_work(&session, &p.remote, &first, a.clone(), &|| Ok(()))
            .is_err()
    );
    assert!(
        p.runtime
            .lock()
            .unwrap()
            .admit_calibrated_work(&session, &p.session, &first, a.clone(), &|| Err(
                "revoked".into()
            ))
            .is_err()
    );
    assert_eq!(snapshot(&p), state);
    assert_eq!(
        std::fs::read(p.f.dir.path().join("executor")).unwrap(),
        before
    );
    let clock = p.clock.clone();
    assert!(
        p.runtime
            .lock()
            .unwrap()
            .admit_calibrated_work(&session, &p.session, &first, a, &|| {
                clock.store(1_000_100, Ordering::SeqCst);
                Ok(())
            })
            .is_err()
    );
    assert_eq!(snapshot(&p), state);
    assert_eq!(
        std::fs::read(p.f.dir.path().join("executor")).unwrap(),
        before
    );
    p.close().await;
}
