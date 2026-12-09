//! Compiled-guest post-execution expiry; real Store positives live in hub.
use super::*;
use crate::{NativeSchedule, RuntimeEntryApply, RuntimeEntryAuthority};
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
    let p = Pair::with_native_code(378_159_776_647, 105_118_250_710, None, Some(code)).await;
    p.enroll().await;
    p.f.emit();
    drop(router(&p));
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
        assert!(result.is_err());
        assert_eq!(runtime.state.runtime.files, before);
        assert!(runtime.state.runtime.unresolved_attempt.is_some());
        assert_eq!(
            runtime.state.work_admissions[evidence.request()].event,
            assignment
        );
    }
    p.close().await;
}
