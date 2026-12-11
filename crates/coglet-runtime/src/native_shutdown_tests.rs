use super::*;

#[test]
fn shutdown_does_not_invent_a_journal_for_an_entered_failure() {
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("unknown.wal");
    let setup = fixture();
    let mut service = RuntimeService::open(&wal, &setup, 32).unwrap();
    service
        .enqueue(setup["inputs"]["events"][0].clone())
        .unwrap();
    let run = service.prepare_detached(&setup["inputs"]).unwrap().unwrap();
    let shared = Arc::new(Mutex::new(service));
    struct FailedEngine(Arc<Mutex<RuntimeService>>);
    impl Engine for FailedEngine {
        fn execute(&mut self, _: &Value, _: &mut StepHost) -> Result<EngineReport> {
            assert!(!self.0.lock().unwrap().begin_native_shutdown());
            Err("injected entered worker failure".into())
        }
    }
    assert!(
        RuntimeService::execute_detached(
            &shared,
            run,
            &mut FailedEngine(shared.clone()),
            &|f| f(),
            &|_, _| Ok(()),
        )
        .is_err()
    );
    let mut locked = shared.lock().unwrap();
    assert!(locked.state.runtime.records().is_empty());
    assert!(locked.state.runtime.unresolved_attempt.is_some());
    let before = std::fs::read(&wal).unwrap();
    // The production native worker drops its in-process reservation on return.
    locked.detached_execution = false;
    assert!(locked.begin_native_shutdown());
    assert_eq!(std::fs::read(&wal).unwrap(), before);
    assert!(locked.state.runtime.unresolved_attempt.is_some());
}

#[test]
fn shutdown_refuses_prepared_guest_before_entry_but_retains_entered_return() {
    for entered in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let setup = fixture();
        let mut service =
            RuntimeService::open(&dir.path().join("shutdown.wal"), &setup, 32).unwrap();
        service
            .enqueue(setup["inputs"]["events"][0].clone())
            .unwrap();
        let run = service.prepare_detached(&setup["inputs"]).unwrap().unwrap();
        let shared = Arc::new(Mutex::new(service));
        struct ReturningEngine {
            inner: MockEngine,
            service: Arc<Mutex<RuntimeService>>,
        }
        impl Engine for ReturningEngine {
            fn execute(&mut self, inputs: &Value, host: &mut StepHost) -> Result<EngineReport> {
                let report = self.inner.execute(inputs, host)?;
                // Parent EOF after native return, before original WAL reconciliation.
                assert!(!self.service.lock().unwrap().begin_native_shutdown());
                Ok(report)
            }
        }
        if !entered {
            let locked = shared.lock().unwrap();
            let stop_native = locked.native_shutdown_trigger();
            // Supervisor can fence entries while coordinator custody is held.
            stop_native();
            assert!(
                locked
                    .native_stopping
                    .load(std::sync::atomic::Ordering::Acquire)
            );
        }
        let result = RuntimeService::execute_detached(
            &shared,
            run,
            &mut ReturningEngine {
                inner: MockEngine::new(setup["guest_script"].clone()),
                service: shared.clone(),
            },
            &|f| f(),
            &|_, _| Ok(()),
        );
        let locked = shared.lock().unwrap();
        if entered {
            result.unwrap();
            assert_eq!(locked.state.runtime.records().len(), 1);
            assert!(locked.state.runtime.unresolved_attempt.is_none());
        } else {
            assert!(result.is_err());
            assert!(locked.state.runtime.records().is_empty());
            assert!(locked.state.runtime.unresolved_attempt.is_none());
        }
    }
}
