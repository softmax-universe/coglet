use super::*;

#[test]
fn disposable_has_no_file_or_spill_and_never_enters_sync() {
    let mut store = DurableStore::disposable();
    assert!(store.file.is_none());
    assert!(!store.journal.has_spill());
    store.enable_phase_sink();
    let sink = store.phase_sink().unwrap();
    for n in 0..20 {
        store.commit(&json!({"n":n}), None).unwrap();
    }
    let snapshot = sink.snapshot();
    assert!(!snapshot.entries[..snapshot.count].iter().any(|e| matches!(
        e.phase,
        Phase::WalSyncEnter | Phase::WalSyncDone | Phase::WalWriteDone
    )));
    assert_eq!(store.state(), Some(&json!({"n":19})));
    let mut frames = Vec::new();
    store.export_frames(&mut frames).unwrap();
    let adopted = DurableStore::adopt_disposable(frames.clone().into()).unwrap();
    assert_eq!(adopted.state(), store.state());
    let mut exact = Vec::new();
    adopted.export_frames(&mut exact).unwrap();
    assert_eq!(exact, frames);
}

#[cfg(feature = "native-engine")]
#[test]
fn durable_still_calls_sync_disposable_does_not() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let calls = Arc::new(AtomicUsize::new(0));
    let dir = tempfile::tempdir().unwrap();
    let mut durable = DurableStore::open(&dir.path().join("wal")).unwrap();
    let count = calls.clone();
    durable.during_sync = Some(Box::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
    }));
    durable.commit(&json!({"n":1}), None).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let mut memory = DurableStore::disposable();
    let count = calls.clone();
    memory.during_sync = Some(Box::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
    }));
    memory.commit(&json!({"n":1}), None).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
