// Included under clock::tests to exercise real RuntimeService/WAL custody with
// deterministic kernel faults. These are not installed-host/provider proofs.
#[test]
fn source_watch_missing_anchor_is_read_only_and_requires_explicit_initialization() {
    use crate::RuntimeClockSource;
    use std::sync::{Arc, Mutex};
    let (dir, setup) = fixture("source-missing-anchor");
    let path = dir.join("wal");
    let service = Arc::new(Mutex::new(RuntimeService::open(&path, &setup, 128).unwrap()));
    let before = std::fs::read(&path).unwrap();
    let error = RuntimeClockSource::bind(service.clone()).err().unwrap();
    assert_eq!(error, "runtime clock mapping missing");
    assert_eq!(std::fs::read(&path).unwrap(), before);
    // A failed observation must not poison a not-yet-established epoch. This
    // disposable fixture uses the public native initializer, not WAL rewriting.
    service.lock().unwrap().supervised_now().unwrap();
    let initialized = std::fs::read(&path).unwrap();
    let source = RuntimeClockSource::bind(service.clone()).unwrap();
    assert_eq!(source.observe().unwrap().coglet(), setup["manifest"]["id"]);
    assert_eq!(std::fs::read(&path).unwrap(), initialized);
    drop(source);
    drop(service);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn source_watch_fences_rollback_above_durable_time_across_clones() {
    use crate::RuntimeClockSource;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    let (dir, setup) = fixture("source-floor");
    let path = dir.join("wal");
    let mut service = RuntimeService::open(&path, &setup, 128).unwrap();
    assert!(
        RuntimeClockSource::bind(Arc::new(Mutex::new(
            RuntimeService::open(&dir.join("missing"), &setup, 128,).unwrap()
        )))
        .is_err()
    );
    service.supervised_at("boot-a".into(), 100).unwrap();
    let clock = Arc::new(AtomicU64::new(200));
    let sample = clock.clone();
    service.test_clock_sample = Some(Arc::new(move || {
        Ok(("boot-a".into(), sample.load(Ordering::SeqCst)))
    }));
    let service = Arc::new(Mutex::new(service));
    let source = RuntimeClockSource::bind(service.clone()).unwrap();
    let same = source.clone();
    assert!(source.same_source(&same));
    let other = RuntimeClockSource::bind(service.clone()).unwrap();
    assert!(
        !source.same_source(&other),
        "matching anchors cannot substitute new custody"
    );
    let before = std::fs::read(&path).unwrap();
    clock.store(300, Ordering::SeqCst);
    assert_eq!(source.observe().unwrap().logical_us(), 200);
    // Rollback is still ABOVE runtime.time and anchor. The raw observation is
    // valid metadata, but is NOT current relative to this source's last read.
    clock.store(250, Ordering::SeqCst);
    assert!(
        service
            .lock()
            .unwrap()
            .supervised_clock_observation()
            .is_ok()
    );
    assert!(same.observe().unwrap_err().contains("rolled back"));
    clock.store(400, Ordering::SeqCst);
    assert!(source.observe().unwrap_err().contains("invalidated"));
    assert!(other.observe().unwrap_err().contains("invalidated"));
    assert!(RuntimeClockSource::bind(service.clone()).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    drop(source);
    drop(same);
    drop(other);
    drop(service);
    // Actual reopen can create NEW custody, never restore the old watch. No
    // persisted admission/permit is recovered merely by reopening this WAL.
    let mut recovered = RuntimeService::open(&path, &setup, 128).unwrap();
    recovered.test_clock_sample = Some(Arc::new(|| Ok(("boot-a".into(), 500))));
    let new = RuntimeClockSource::bind(Arc::new(Mutex::new(recovered))).unwrap();
    assert_eq!(new.observe().unwrap().logical_us(), 400);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    drop(new);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn source_watch_refuses_changed_anchor_or_identity_and_stays_invalid() {
    use crate::RuntimeClockSource;
    use std::sync::{Arc, Mutex};
    for mode in [
        "anchor", "identity", "missing", "boot", "overflow", "sample", "instance",
    ] {
        let (dir, setup) = fixture(&format!("source-{mode}"));
        let path = dir.join("wal");
        let mut service = RuntimeService::open(&path, &setup, 128).unwrap();
        service.supervised_at("boot-a".into(), 100).unwrap();
        service.test_clock_sample = Some(Arc::new(|| Ok(("boot-a".into(), 200))));
        let original_anchor = service.state.clock_anchor.clone();
        let original_id = service.state.runtime.manifest["id"].clone();
        let original_instance = service.policy_instance.clone();
        let service = Arc::new(Mutex::new(service));
        let source = RuntimeClockSource::bind(service.clone()).unwrap();
        let before = std::fs::read(&path).unwrap();
        {
            let mut runtime = service.lock().unwrap();
            match mode {
                "anchor" => runtime.state.clock_anchor.as_mut().unwrap().runtime_micros += 1,
                "identity" => {
                    runtime.state.runtime.manifest["id"] =
                        json!(format!("coglet:{}", "f".repeat(64)))
                }
                "missing" => runtime.state.clock_anchor = None,
                "sample" => {
                    runtime.test_clock_sample =
                        Some(Arc::new(|| Err("kernel sample failed".into())))
                }
                "instance" => runtime.policy_instance = None,
                "boot" => runtime.test_clock_sample = Some(Arc::new(|| Ok(("boot-b".into(), 200)))),
                "overflow" => {
                    runtime.state.clock_anchor.as_mut().unwrap().runtime_micros = u64::MAX
                }
                _ => unreachable!(),
            }
        }
        assert!(source.observe().is_err(), "{mode}");
        {
            let mut runtime = service.lock().unwrap();
            runtime.state.clock_anchor = original_anchor;
            runtime.state.runtime.manifest["id"] = original_id;
            runtime.policy_instance = original_instance;
            runtime.test_clock_sample = Some(Arc::new(|| Ok(("boot-a".into(), 300))));
            assert!(runtime.supervised_clock_observation().is_ok());
        }
        assert!(
            source.observe().unwrap_err().contains("invalidated"),
            "{mode}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
        drop(source);
        drop(service);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn source_watch_contention_is_not_clock_invalidation_and_observes_actual_kernel() {
    use crate::RuntimeClockSource;
    use std::sync::{Arc, Mutex};
    let (dir, setup) = fixture("source-live");
    let path = dir.join("wal");
    let mut service = RuntimeService::open(&path, &setup, 128).unwrap();
    service.supervised_now().unwrap();
    let service = Arc::new(Mutex::new(service));
    let source = RuntimeClockSource::bind(service.clone()).unwrap();
    let first = source.observe().unwrap();
    let before = std::fs::read(&path).unwrap();
    {
        let _held = service.lock().unwrap();
        assert!(source.observe().unwrap_err().contains("busy"));
        assert!(RuntimeClockSource::bind(service.clone()).is_err());
    }
    std::thread::sleep(std::time::Duration::from_millis(2));
    let next = source.observe().unwrap();
    assert_eq!(next.anchor(), first.anchor());
    assert_eq!(next.coglet(), first.coglet());
    assert!(next.logical_us() > first.logical_us());
    assert!(next.continuous_us() > first.continuous_us());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    drop(source);
    drop(service);
    std::fs::remove_dir_all(dir).unwrap();
}
#[test]
fn source_watch_cannot_follow_same_anchor_same_wal_runtime_replacement() {
    use crate::RuntimeClockSource;
    use std::sync::{Arc, Mutex};
    let (dir, setup) = fixture("source-replaced");
    let path = dir.join("wal");
    let mut original = RuntimeService::open(&path, &setup, 128).unwrap();
    original.supervised_now().unwrap();
    let original = Arc::new(Mutex::new(original));
    let source = RuntimeClockSource::bind(original.clone()).unwrap();
    let first = source.observe().unwrap();
    let before = std::fs::read(&path).unwrap();
    // A caller still holding the exact same Arc cannot launder a new native
    // coordinator open into an old request's live custody.
    let placeholder = RuntimeService::open(&dir.join("placeholder"), &setup, 128).unwrap();
    let retired = std::mem::replace(&mut *original.lock().unwrap(), placeholder);
    drop(retired);
    let reopened = RuntimeService::open(&path, &setup, 128).unwrap();
    let next = reopened.supervised_clock_observation().unwrap();
    assert_eq!(first.anchor(), next.anchor());
    assert_eq!(first.coglet(), next.coglet());
    assert_ne!(first.instance(), next.instance());
    *original.lock().unwrap() = reopened;
    assert!(source.observe().is_err());
    assert!(source.observe().unwrap_err().contains("invalidated"));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    drop(source);
    drop(original);
    std::fs::remove_dir_all(dir).unwrap();
}
#[test]
fn source_watch_retains_original_exclusive_wal_until_last_clone_drops() {
    use crate::RuntimeClockSource;
    use std::sync::{Arc, Mutex};
    let (dir, setup) = fixture("source-owns-wal");
    let path = dir.join("wal");
    let mut runtime = RuntimeService::open(&path, &setup, 128).unwrap();
    runtime.supervised_now().unwrap();
    let runtime = Arc::new(Mutex::new(runtime));
    let source = RuntimeClockSource::bind(runtime.clone()).unwrap();
    let retained = source.clone();
    let before = std::fs::read(&path).unwrap();
    drop(runtime);
    drop(source);
    let error = match crate::DurableStore::open_completed(&path) {
        Ok(_) => panic!("retained source lost WAL custody"),
        Err(e) => e,
    };
    assert!(error.starts_with("WAL already owned:"), "{error}");
    assert!(retained.observe().is_ok());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    drop(retained);
    let reopened = crate::DurableStore::open_completed(&path).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), before);
    drop(reopened);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn source_watch_runtime_poison_is_sticky_and_not_a_contention_retry() {
    use crate::RuntimeClockSource;
    use std::sync::{Arc, Mutex};
    let (dir, setup) = fixture("source-poison");
    let path = dir.join("wal");
    let mut runtime = RuntimeService::open(&path, &setup, 128).unwrap();
    runtime.supervised_now().unwrap();
    let runtime = Arc::new(Mutex::new(runtime));
    let source = RuntimeClockSource::bind(runtime.clone()).unwrap();
    let clone = source.clone();
    let before = std::fs::read(&path).unwrap();
    let poison = runtime.clone();
    assert!(
        std::thread::spawn(move || {
            let _held = poison.lock().unwrap();
            panic!("intentional fixture poison");
        })
        .join()
        .is_err()
    );
    assert!(source.observe().is_err());
    // Only fixture code repairs the mutex to verify the source remains fenced.
    runtime.clear_poison();
    assert!(
        runtime
            .lock()
            .unwrap()
            .supervised_clock_observation()
            .is_ok()
    );
    assert!(clone.observe().unwrap_err().contains("invalidated"));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    drop(source);
    drop(clone);
    drop(runtime);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn source_watch_parallel_clones_have_one_floor_and_nonblocking_contention() {
    use crate::RuntimeClockSource;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    let (dir, setup) = fixture("source-parallel");
    let path = dir.join("wal");
    let mut runtime = RuntimeService::open(&path, &setup, 128).unwrap();
    runtime.supervised_at("boot-a".into(), 100).unwrap();
    let entered = Arc::new(std::sync::Barrier::new(2));
    let release = Arc::new(std::sync::Barrier::new(2));
    let block = Arc::new(AtomicBool::new(false));
    let (entry, exit, enabled) = (entered.clone(), release.clone(), block.clone());
    runtime.test_clock_sample = Some(Arc::new(move || {
        if enabled.load(Ordering::SeqCst) {
            entry.wait();
            exit.wait();
        }
        Ok(("boot-a".into(), 200))
    }));
    let runtime = Arc::new(Mutex::new(runtime));
    let source = RuntimeClockSource::bind(runtime.clone()).unwrap();
    block.store(true, Ordering::SeqCst);
    let worker = source.clone();
    let join = std::thread::spawn(move || worker.observe());
    entered.wait(); // actual clock callback holds source state and runtime
    assert!(source.observe().unwrap_err().contains("busy"));
    block.store(false, Ordering::SeqCst);
    release.wait();
    let first = join.join().unwrap().unwrap();
    let next = source.observe().unwrap();
    assert_eq!(first, next);
    drop(source);
    drop(runtime);
    std::fs::remove_dir_all(dir).unwrap();
}
