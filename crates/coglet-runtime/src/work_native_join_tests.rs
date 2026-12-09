//! Explicit compiled-guest qualification: no substitute guest or mock executor.
use super::*;
use crate::{NativeSchedule, RuntimeEntryApply, RuntimeEntryAuthority};
struct WorkGate {
    event: Value,
    deadline: u64,
    calls: AtomicU64,
    expire: bool,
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
        if self.calls.fetch_add(1, Ordering::SeqCst) == 2 && self.expire {
            self.clock.store(1_000_100, Ordering::SeqCst);
        }
        apply(&|| Ok(()))
    }
}
#[tokio::test]
#[ignore = "build fast-loop-work wasm32-wasip1 release and set COGLET_WORK_JOIN_WASM"]
async fn calibrated_native_memory_join_success_and_expiry_preserve_original() {
    let code = std::fs::read(std::env::var("COGLET_WORK_JOIN_WASM").expect("compiled guest path"))
        .unwrap();
    let code = coglet_transform::rewrite(
        &code,
        &coglet_transform::Pins {
            max_bytes: 8 * 1024 * 1024,
            max_ops: 5_000_000,
            ..Default::default()
        },
    )
    .expect("qualify compiled scalar guest")
    .output;
    for expire in [false, true] {
        let p = Pair::with_native_code(378_159_776_647, 105_118_250_710, None, Some(code.clone()))
            .await;
        p.enroll().await;
        p.f.emit();
        drop(router(&p));
        // Same fixture's authenticated intent catalog, now advertising both directions.
        let session = crate::surface::work_native_test_session(
            &source(),
            p.f.action["args"]["executor"].as_str().unwrap(),
            105_118_250_710,
        );
        let evidence = p.calibrate("a").await.unwrap();
        let assignment = event(&p, 1);
        let gate = Arc::new(WorkGate {
            event: assignment.clone(),
            deadline: evidence.deadline().local_deadline,
            calls: AtomicU64::new(0),
            expire,
            clock: p.clock.clone(),
        });
        {
            let mut runtime = p.runtime.lock().unwrap();
            runtime.bind_entry_authority(gate.clone()).unwrap();
            runtime
                .admit_calibrated_work(&session, &p.session, &assignment, evidence.clone(), &|| {
                    Ok(())
                })
                .unwrap();
            runtime
                .enable_native(NativeSchedule {
                    trace_id: p.setup["inputs"]["trace_id"].as_str().unwrap().into(),
                    seed: 7,
                    runtime_bytes: 128 * 1024 * 1024,
                    stack_bytes: 256 * 1024,
                })
                .unwrap();
            assert!(
                runtime
                    .run_next(&p.setup["inputs"], &mut MockEngine::new(json!({})))
                    .is_err()
            );
        }
        let before = p.runtime.lock().unwrap().state.runtime.files.clone();
        let result = RuntimeService::run_native(&p.runtime, &session, 105_118_250_710);
        {
            let runtime = p.runtime.lock().unwrap();
            assert_eq!(gate.calls.load(Ordering::SeqCst), 3, "{result:?}");
            if expire {
                assert!(result.is_err());
                assert_eq!(runtime.state.runtime.files, before);
                assert!(runtime.state.runtime.unresolved_attempt.is_some());
            } else {
                result.unwrap();
                assert!(runtime.state.runtime.unresolved_attempt.is_none());
                let memory = runtime
                    .state
                    .runtime
                    .files
                    .files()
                    .get("/data/memory-state.json")
                    .expect("remember committed");
                assert!(
                    String::from_utf8(hex::decode(memory).unwrap())
                        .unwrap()
                        .contains("synthetic cobalt key")
                );
                let action = runtime
                    .state
                    .runtime
                    .pending_actions
                    .values()
                    .next()
                    .expect("completion retained");
                assert_eq!(action["capability"], "intent.complete");
                assert!(RuntimeService::work_publication_retired(
                    &runtime.state,
                    action
                ));
                assert_eq!(
                    runtime.state.work_admissions[evidence.request()].event,
                    assignment
                );
            }
        }
        p.close().await;
    }
}
