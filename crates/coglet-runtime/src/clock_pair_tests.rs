// Nested clock metadata only; not installed private/provider qualification.
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

fn services(name: &str) -> (std::path::PathBuf, Value, RuntimeService, RuntimeService) {
    let (dir, setup) = fixture(name);
    let parent = RuntimeService::open(&dir.join("parent.wal"), &setup, 128).unwrap();
    let child = RuntimeService::open(&dir.join("child.wal"), &setup, 128).unwrap();
    (dir, setup, parent, child)
}

#[test]
fn nested_mapping_uses_one_sample_and_both_original_recovered_epochs() {
    let (dir, setup, mut parent, mut child) = services("nested-original");
    parent.state.runtime.time = 40;
    child.state.runtime.time = 900;
    parent.supervised_at("boot-a".into(), 100).unwrap();
    child.supervised_at("boot-a".into(), 500).unwrap();
    drop((parent, child));
    let mut parent = RuntimeService::open(&dir.join("parent.wal"), &setup, 128).unwrap();
    let mut child = RuntimeService::open(&dir.join("child.wal"), &setup, 128).unwrap();
    let samples = Arc::new(AtomicUsize::new(0));
    let calls = samples.clone();
    parent.test_clock_sample = Some(Arc::new(move || {
        assert_eq!(calls.fetch_add(1, Ordering::SeqCst), 0);
        Ok(("boot-a".into(), 1000))
    }));
    child.test_clock_sample = Some(Arc::new(|| panic!("must not resample child kernel time")));
    let before_parent = std::fs::read(dir.join("parent.wal")).unwrap();
    let before_child = std::fs::read(dir.join("child.wal")).unwrap();
    assert_eq!(
        parent.supervised_clock_pair(&child).unwrap(),
        (40 + (1000 - 100), 900 + (1000 - 500), 1000)
    );
    assert_eq!(samples.load(Ordering::SeqCst), 1);
    assert_eq!(
        std::fs::read(dir.join("parent.wal")).unwrap(),
        before_parent
    );
    assert_eq!(std::fs::read(dir.join("child.wal")).unwrap(), before_child);
    drop((parent, child));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nested_mapping_refuses_each_missing_epoch_without_creating_one() {
    let (dir, _, mut parent, mut child) = services("nested-missing");
    parent.test_clock_sample = Some(Arc::new(|| Ok(("boot-a".into(), 1000))));
    let before_parent = std::fs::read(dir.join("parent.wal")).unwrap();
    let before_child = std::fs::read(dir.join("child.wal")).unwrap();
    assert!(
        parent
            .supervised_clock_pair(&child)
            .unwrap_err()
            .contains("mapping missing")
    );
    assert_eq!(
        std::fs::read(dir.join("parent.wal")).unwrap(),
        before_parent
    );
    assert_eq!(std::fs::read(dir.join("child.wal")).unwrap(), before_child);
    parent.supervised_at("boot-a".into(), 100).unwrap();
    let before_parent = std::fs::read(dir.join("parent.wal")).unwrap();
    assert!(
        parent
            .supervised_clock_pair(&child)
            .unwrap_err()
            .contains("mapping missing")
    );
    assert_eq!(
        std::fs::read(dir.join("parent.wal")).unwrap(),
        before_parent
    );
    assert_eq!(std::fs::read(dir.join("child.wal")).unwrap(), before_child);
    // Only child established: the parent must still independently refuse.
    parent.state.clock_anchor = None;
    child.supervised_at("boot-a".into(), 100).unwrap();
    let before_child = std::fs::read(dir.join("child.wal")).unwrap();
    assert!(
        parent
            .supervised_clock_pair(&child)
            .unwrap_err()
            .contains("mapping missing")
    );
    assert_eq!(
        std::fs::read(dir.join("parent.wal")).unwrap(),
        before_parent
    );
    assert_eq!(std::fs::read(dir.join("child.wal")).unwrap(), before_child);
    drop((parent, child));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nested_mapping_refuses_fault_in_either_epoch_and_never_repairs_wal() {
    let (dir, _, mut parent, mut child) = services("nested-faults");
    parent.supervised_at("boot-a".into(), 100).unwrap();
    child.supervised_at("boot-a".into(), 100).unwrap();
    parent.test_clock_sample = Some(Arc::new(|| Ok(("boot-a".into(), 1000))));
    let before_parent = std::fs::read(dir.join("parent.wal")).unwrap();
    let before_child = std::fs::read(dir.join("child.wal")).unwrap();
    let good_parent = parent.state.clock_anchor.clone();
    let good_child = child.state.clock_anchor.clone();
    for which in 0..2 {
        for mode in 0..4 {
            let service = if which == 0 { &mut parent } else { &mut child };
            let anchor = service.state.clock_anchor.as_mut().unwrap();
            let expected = match mode {
                0 => {
                    anchor.boot = "boot-b".into();
                    "reboot"
                }
                1 => {
                    anchor.boot_micros = 1001;
                    "rollback"
                }
                2 => {
                    anchor.runtime_micros = u64::MAX;
                    "overflow"
                }
                3 => {
                    service.state.runtime.time = 1001;
                    "behind durable runtime"
                }
                _ => unreachable!(),
            };
            let error = parent.supervised_clock_pair(&child).unwrap_err();
            assert!(
                error.contains(expected),
                "owner={which} mode={mode}: {error}"
            );
            assert_eq!(
                std::fs::read(dir.join("parent.wal")).unwrap(),
                before_parent
            );
            assert_eq!(std::fs::read(dir.join("child.wal")).unwrap(), before_child);
            parent.state.clock_anchor = good_parent.clone();
            child.state.clock_anchor = good_child.clone();
            parent.state.runtime.time = 0;
            child.state.runtime.time = 0;
        }
    }
    parent.test_clock_sample = Some(Arc::new(|| Err("native sample unavailable".into())));
    assert!(
        parent
            .supervised_clock_pair(&child)
            .unwrap_err()
            .contains("native sample unavailable")
    );
    assert_eq!(
        std::fs::read(dir.join("parent.wal")).unwrap(),
        before_parent
    );
    assert_eq!(std::fs::read(dir.join("child.wal")).unwrap(), before_child);
    drop((parent, child));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nested_mapping_resamples_actual_native_clock_across_two_owned_wals() {
    let (dir, setup, mut parent, mut child) = services("nested-native");
    parent.supervised_now().unwrap();
    child.supervised_now().unwrap();
    drop((parent, child));
    let parent = RuntimeService::open(&dir.join("parent.wal"), &setup, 128).unwrap();
    let child = RuntimeService::open(&dir.join("child.wal"), &setup, 128).unwrap();
    let before_parent = std::fs::read(dir.join("parent.wal")).unwrap();
    let before_child = std::fs::read(dir.join("child.wal")).unwrap();
    let first = parent.supervised_clock_pair(&child).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2));
    let next = parent.supervised_clock_pair(&child).unwrap();
    assert!(next.2 > first.2);
    assert_eq!(next.0 - first.0, next.2 - first.2);
    assert_eq!(next.1 - first.1, next.2 - first.2);
    assert_eq!(
        std::fs::read(dir.join("parent.wal")).unwrap(),
        before_parent
    );
    assert_eq!(std::fs::read(dir.join("child.wal")).unwrap(), before_child);
    drop((parent, child));
    std::fs::remove_dir_all(dir).unwrap();
}
