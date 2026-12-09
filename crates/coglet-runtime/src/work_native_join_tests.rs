use super::*;
use crate::{RuntimeEntryApply, RuntimeEntryAuthority};
#[macro_use]
#[path = "../tests/support/work_execution.rs"]
mod work_fixture;
struct WorkGate {
    event: Value,
    deadline: u64,
    calls: AtomicU64,
    clock: Arc<AtomicU64>,
}
impl RuntimeEntryAuthority for WorkGate {
    fn with_current(&self, _: &str, _: &mut RuntimeEntryApply<'_>) -> crate::Result<()> {
        panic!("calibrated Work must not borrow target-only authority")
    }
    fn with_work_current(
        &self,
        target: &str,
        event: &Value,
        deadline: u64,
        apply: &mut RuntimeEntryApply<'_>,
    ) -> crate::Result<()> {
        assert_eq!(event, &self.event);
        assert_eq!(event["payload"]["executor"], target);
        assert_eq!(deadline, self.deadline);
        if self.calls.fetch_add(1, Ordering::SeqCst) == 2 {
            self.clock.store(1_000_100, Ordering::SeqCst);
        }
        apply(&|| Ok(()))
    }
}
#[tokio::test]
#[ignore = "build fast-loop-work wasm32-wasip1 release and set COGLET_WORK_JOIN_WASM"]
async fn calibrated_native_memory_post_guest_expiry_preserves_original() {
    let code = work_fixture::guest();
    let p = Pair::with_native_code(378_159_776_647, 105_118_250_710, None, Some(code)).await;
    p.enroll().await;
    p.f.emit();
    drop(router(&p));
    let executor = p.f.action["args"]["executor"].as_str().unwrap();
    let session = crate::surface::work_native_test_session(&source(), executor, 105_118_250_710);
    let evidence = p.calibrate("a").await.unwrap();
    let assignment = event(&p, 1);
    let gate = Arc::new(WorkGate {
        event: assignment.clone(),
        deadline: evidence.deadline().local_deadline,
        calls: AtomicU64::new(0),
        clock: p.clock.clone(),
    });
    {
        let mut runtime = p.runtime.lock().unwrap();
        runtime.bind_entry_authority(gate.clone()).unwrap();
        applied! {
            runtime.admit_calibrated_work(&session, &p.session, &assignment, evidence.clone(), &|| Ok(()));
            runtime.enable_native(work_fixture::schedule(&p.setup));
        };
        refused! { runtime.run_next(&p.setup["inputs"], &mut MockEngine::new(json!({}))); };
    }
    let before = p.runtime.lock().unwrap().state.runtime.files.clone();
    let result = RuntimeService::run_native(&p.runtime, &session, 105_118_250_710);
    {
        let runtime = p.runtime.lock().unwrap();
        assert_eq!(gate.calls.load(Ordering::SeqCst), 3, "{result:?}");
        refused! { result; };
        equal! { runtime.state.runtime.files => before; };
        assert!(runtime.state.runtime.unresolved_attempt.is_some());
        equal! { runtime.state.work_admissions[evidence.request()].event => assignment; };
    }
    p.close().await;
}

struct AskGate;
impl RuntimeEntryAuthority for AskGate {
    fn work_llm_enabled(&self) -> bool {
        true
    }
    fn with_current(&self, _: &str, _: &mut RuntimeEntryApply<'_>) -> crate::Result<()> {
        Err("Work only".into())
    }
    fn with_work_current(
        &self,
        _: &str,
        _: &Value,
        _: u64,
        apply: &mut RuntimeEntryApply<'_>,
    ) -> crate::Result<()> {
        apply(&|| Ok(()))
    }
}
#[tokio::test]
#[ignore = "requires compiled Work guest at COGLET_WORK_JOIN_WASM"]
async fn calibrated_native_ask_exact_reply_continuation_and_timer_retirement() {
    let mut p = Pair::with_native_code(
        378_159_776_647,
        105_118_250_710,
        None,
        Some(work_fixture::guest()),
    )
    .await;
    p.f.action["args"]["kind"] = json!("ask");
    p.f.setup["guest_script"]["calls"][0]["argument"] = p.f.action.clone();
    p.enroll().await;
    p.f.emit();
    drop(router(&p));
    let target = p.f.action["args"]["executor"].as_str().unwrap();
    let session = crate::surface::work_native_test_session(&source(), target, 105_118_250_710);
    let evidence = p.calibrate("a").await.unwrap();
    let assignment = event(&p, 1);
    {
        let mut runtime = p.runtime.lock().unwrap();
        runtime.bind_entry_authority(Arc::new(AskGate)).unwrap();
        runtime
            .admit_calibrated_work(&session, &p.session, &assignment, evidence.clone(), &|| {
                Ok(())
            })
            .unwrap();
        runtime
            .enable_native(work_fixture::schedule(&p.setup))
            .unwrap();
    }
    RuntimeService::run_native(&p.runtime, &session, 105_118_250_710).unwrap();
    let id = evidence.request();
    let llm = p.runtime.lock().unwrap().calibrated_work_llm(id).unwrap();
    assert_eq!(llm["input"], json!({"prompt":"synthetic cobalt key"}));
    let reply =
        json!({"request_id":llm["id"],"status":"succeeded","output":{"text":"loopback answer"}});
    {
        let mut rt = p.runtime.lock().unwrap();
        assert_eq!(rt.active_work_request.as_deref(), Some(id));
        let before = serde_json::to_value(&rt.state).unwrap();
        let mut wrong = reply.clone();
        wrong["request_id"] = json!("f".repeat(32));
        assert!(
            rt.stage_calibrated_work_reply(id, &format!("hub:{}", "e".repeat(64)), &wrong, &|| Ok(
                ()
            ))
            .is_err()
        );
        assert!(
            rt.stage_calibrated_work_reply(id, &format!("hub:{}", "f".repeat(64)), &reply, &|| Ok(
                ()
            ))
            .is_err()
        );
        assert!(
            rt.stage_calibrated_work_reply(
                id,
                &format!("hub:{}", "e".repeat(64)),
                &reply,
                &|| Err("revoked".into())
            )
            .is_err()
        );
        assert_eq!(serde_json::to_value(&rt.state).unwrap(), before);
        for text in [String::new(), "x".repeat(4097)] {
            let mut oversized = reply.clone();
            oversized["output"]["text"] = json!(text);
            assert!(
                rt.stage_calibrated_work_reply(
                    id,
                    &format!("hub:{}", "e".repeat(64)),
                    &oversized,
                    &|| Ok(())
                )
                .is_err()
            );
            assert_eq!(serde_json::to_value(&rt.state).unwrap(), before);
        }
        assert!(
            RuntimeService::refuse_work_llm_inbox(
                &rt.state,
                &json!({"kind":"llm.reply","payload":reply})
            )
            .is_err()
        );
        rt.stage_calibrated_work_reply(id, &format!("hub:{}", "e".repeat(64)), &reply, &|| Ok(()))
            .unwrap();
        assert!(
            rt.stage_calibrated_work_reply(id, &format!("hub:{}", "e".repeat(64)), &reply, &|| Ok(
                ()
            ))
            .is_err()
        );
        let next = rt.state.staged_boundary.as_ref().unwrap();
        assert!(next.runtime.pending_llm.is_empty());
        let rows =
            crate::boundary::inbox_with_profile(&next.runtime.files, rt.state.contract_profile)
                .unwrap();
        assert_eq!(
            rows.last().unwrap()["sender"],
            format!("hub:{}", "e".repeat(64))
        );
        assert_eq!(rows.last().unwrap()["event"]["payload"], reply);
        let wake = rt.state.router.events().next().unwrap().clone();
        let mut inputs = json!({"events":[wake],"logical_time":105_118_250_710u64,"grants":["intent.complete","llm.complete"]});
        rt.check_calibrated_work_inputs(&inputs).unwrap();
        inputs["events"][0]["payload"]["index"] = json!(99);
        assert!(rt.check_calibrated_work_inputs(&inputs).is_err());
        inputs["events"] = json!([assignment]);
        assert!(rt.check_calibrated_work_inputs(&inputs).is_err());
    }
    RuntimeService::run_native(&p.runtime, &session, 105_118_250_710).unwrap();
    {
        let rt = p.runtime.lock().unwrap();
        assert!(rt.active_work_request.is_none());
        assert!(rt.state.runtime.pending_llm.is_empty());
        assert_eq!(
            rt.state.runtime.pending_timers[id],
            json!({"id":id,"at":evidence.deadline().local_deadline})
        );
        assert_eq!(
            rt.calibrated_work_completion(id).unwrap()["args"]["summary"],
            "loopback answer"
        );
        assert!(rt.state.runtime.ledger["timers"].contains(id));
    }
    {
        let mut rt = p.runtime.lock().unwrap();
        let deadline = evidence.deadline().local_deadline;
        rt.queue_due_timers_inner(deadline, &|| Ok(())).unwrap();
        assert!(rt.state.router.is_empty());
        // A timeout queued before completion must be removed atomically, too.
        let source = rt.state.runtime.manifest["id"].clone();
        let seq = rt.state.runtime.next_source_seq;
        rt.state.runtime.next_source_seq += 1;
        rt.state.router.enqueue(json!({"source":source,"kind":"runtime.timer",
            "seq":seq,"logical_time":deadline,"payload":{"id":id,"at":deadline},"correlation_id":id})).unwrap();
        let before = serde_json::to_value(&rt.state).unwrap();
        assert!(
            rt.queue_due_timers_inner(deadline, &|| Err("revoked".into()))
                .is_err()
        );
        assert_eq!(serde_json::to_value(&rt.state).unwrap(), before);
        rt.queue_due_timers_inner(deadline, &|| Ok(())).unwrap();
        assert!(rt.state.router.is_empty());
        assert_eq!(
            rt.state.runtime.pending_timers[id],
            json!({"id":id,"at":deadline})
        );
    }
    for task in p.tasks.drain(..) {
        task.abort();
        let _ = task.await;
    }
    p.source = RuntimeClockSource::bind(p.f.service.clone()).unwrap();
    p.runtime = p.f.service.clone();
    let mut reopened = RuntimeService::open_with_catalog(
        &p.f.dir.path().join("executor"),
        &p.setup,
        128,
        p.f.catalog.clone(),
    )
    .unwrap();
    assert!(reopened.check_calibrated_work(id).is_err());
    assert_eq!(
        reopened.state.runtime.pending_timers[id],
        json!({"id":id,"at":evidence.deadline().local_deadline})
    );
    reopened
        .queue_due_timers_inner(evidence.deadline().local_deadline, &|| Ok(()))
        .unwrap();
    assert!(reopened.state.router.is_empty());
    p.close().await;
}
