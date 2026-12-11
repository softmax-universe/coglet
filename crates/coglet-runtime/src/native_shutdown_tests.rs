use super::*;

#[test]
fn shutdown_during_entry_write_refuses_guest_and_preserves_queued_batch() {
    for interrupt_rollback in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let wal = dir.path().join("entry.wal");
        let setup = fixture();
        let mut service = RuntimeService::open(&wal, &setup, 32).unwrap();
        service
            .enqueue(setup["inputs"]["events"][0].clone())
            .unwrap();
        let run = service.prepare_detached(&setup["inputs"]).unwrap().unwrap();
        let stop = service.native_shutdown_trigger();
        let mut writes = 0;
        service.store.before_commit = Some(Box::new(move || {
            writes += 1;
            if writes == 1 {
                stop();
            } else if interrupt_rollback {
                panic!("injected interruption before rollback persistence");
            }
        }));
        let entered = Arc::new(std::sync::atomic::AtomicBool::new(false));
        struct MustNotEnter(Arc<std::sync::atomic::AtomicBool>);
        impl Engine for MustNotEnter {
            fn execute(&mut self, _: &Value, _: &mut StepHost) -> Result<EngineReport> {
                self.0.store(true, std::sync::atomic::Ordering::Release);
                panic!("guest entered after shutdown during entry write");
            }
        }
        let shared = Arc::new(Mutex::new(service));
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            RuntimeService::execute_detached(
                &shared,
                run,
                &mut MustNotEnter(entered.clone()),
                &|f| f(),
                &|_, _| Ok(()),
            )
        }));
        assert!(!entered.load(std::sync::atomic::Ordering::Acquire));
        if interrupt_rollback {
            assert!(outcome.is_err());
        } else {
            assert_eq!(outcome.unwrap().unwrap_err(), "permission_denied");
        }
        let locked = shared.lock().unwrap_or_else(|e| e.into_inner());
        assert!(locked.state.runtime.records().is_empty());
        assert_eq!(locked.queued(), 1);
        assert_eq!(
            locked.state.runtime.unresolved_attempt.is_some(),
            interrupt_rollback
        );
        assert_eq!(
            locked.store.state().unwrap()["runtime"]["unresolved_attempt"].is_null(),
            !interrupt_rollback
        );
        drop(locked);
        drop(shared);
        let reopened = crate::DurableStore::open(&wal).unwrap();
        assert_eq!(
            reopened.state().unwrap()["runtime"]["unresolved_attempt"].is_null(),
            !interrupt_rollback
        );
    }
}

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
