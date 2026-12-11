use super::*;

#[test]
fn shutdown_refuses_prepared_guest_before_entry_but_retains_entered_return() {
    for entered in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let setup = fixture();
        let mut service = RuntimeService::open(&dir.path().join("shutdown.wal"), &setup, 32).unwrap();
        service.enqueue(setup["inputs"]["events"][0].clone()).unwrap();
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
            assert!(!shared.lock().unwrap().begin_native_shutdown());
        }
        let result = RuntimeService::execute_detached(
            &shared, run,
            &mut ReturningEngine { inner: MockEngine::new(setup["guest_script"].clone()), service: shared.clone() },
            &|f| f(), &|_, _| Ok(()),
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
