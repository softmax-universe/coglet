//! Deterministic lock/expiry probes; real Store/native composition lives in the
//! runtime_entry_authority integration target (normal library crate identity).
use super::*;
use crate::{RuntimeEntryAuthority, entry_authority::EntryAuthority};
use std::sync::atomic::{AtomicU64, Ordering};

struct SqlGate {
    db: Mutex<rusqlite::Connection>,
    now: Arc<AtomicU64>,
}
impl RuntimeEntryAuthority for SqlGate {
    fn with_current(&self, _: &str, apply: &mut crate::RuntimeEntryApply<'_>) -> Result<()> {
        let mut db = self.db.lock().unwrap();
        let _tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        apply(&|| {
            if self.now.load(Ordering::SeqCst) < 1000 {
                Ok(())
            } else {
                Err("permission_denied".into())
            }
        })
    }
}
fn bound() -> (
    tempfile::TempDir,
    Value,
    Arc<Mutex<RuntimeService>>,
    Arc<SqlGate>,
) {
    let dir = tempfile::tempdir().unwrap();
    let setup = super::fixture();
    let mut service = RuntimeService::open(&dir.path().join("state.wal"), &setup, 32).unwrap();
    service
        .enqueue(setup["inputs"]["events"][0].clone())
        .unwrap();
    let db = rusqlite::Connection::open(dir.path().join("authority.db")).unwrap();
    db.execute_batch("CREATE TABLE authority(value INTEGER); INSERT INTO authority VALUES(1)")
        .unwrap();
    let gate = Arc::new(SqlGate {
        db: Mutex::new(db),
        now: Arc::new(AtomicU64::new(10)),
    });
    service.bind_entry_authority(gate.clone()).unwrap();
    (dir, setup, Arc::new(Mutex::new(service)), gate)
}
fn prepare(shared: &Arc<Mutex<RuntimeService>>, setup: &Value) -> DetachedRun {
    EntryAuthority::capture(shared)
        .unwrap()
        .with(|recheck| {
            shared
                .lock()
                .unwrap()
                .prepare_detached_batch_current(&setup["inputs"], false, recheck)
        })
        .unwrap()
        .unwrap()
}
struct CheckUnlocked {
    inner: MockEngine,
    service: Arc<Mutex<RuntimeService>>,
    gate: Arc<SqlGate>,
    path: std::path::PathBuf,
    entered: bool,
}
impl Engine for CheckUnlocked {
    fn execute(&mut self, inputs: &Value, host: &mut StepHost) -> Result<EngineReport> {
        assert!(self.service.try_lock().is_ok(), "WAL held across guest");
        assert!(self.gate.db.try_lock().is_ok(), "SQL held across guest");
        let operator = rusqlite::Connection::open(&self.path).unwrap();
        coglet_common::sqlite::busy_timeout(&operator, std::time::Duration::ZERO).unwrap();
        operator
            .execute("UPDATE authority SET value=value+1", [])
            .unwrap();
        self.entered = true;
        self.inner.execute(inputs, host)
    }
}
#[test]
fn entry_authority_releases_sql_and_wal_before_engine() {
    let (dir, setup, shared, gate) = bound();
    let run = prepare(&shared, &setup);
    let mut engine = CheckUnlocked {
        inner: MockEngine::new(setup["guest_script"].clone()),
        service: shared.clone(),
        gate,
        path: dir.path().join("authority.db"),
        entered: false,
    };
    RuntimeService::execute_detached(&shared, run, &mut engine, &|f| f(), &|_, _| Ok(())).unwrap();
    assert!(engine.entered);
    assert_eq!(shared.lock().unwrap().records().len(), 1);
}
#[test]
fn entry_authority_expiry_during_wal_commit_restores_known_no_guest() {
    let (_dir, setup, shared, gate) = bound();
    let run = prepare(&shared, &setup);
    let advance = gate.now.clone();
    shared.lock().unwrap().test_before_next_commit(move || {
        advance.store(1000, Ordering::SeqCst);
    });
    let mut engine = MockEngine::new(setup["guest_script"].clone());
    assert_eq!(
        RuntimeService::execute_detached(&shared, run, &mut engine, &|f| f(), &|_, _| Ok(())),
        Err("permission_denied".into())
    );
    let locked = shared.lock().unwrap();
    assert!(locked.records().is_empty());
    assert!(locked.state.runtime.unresolved_attempt.is_none());
    assert_eq!(locked.queued(), 1);
}
#[test]
fn entry_authority_stale_unbound_capture_cannot_bypass_new_binding() {
    let dir = tempfile::tempdir().unwrap();
    let setup = super::fixture();
    let shared = Arc::new(Mutex::new(
        RuntimeService::open(&dir.path().join("wal"), &setup, 32).unwrap(),
    ));
    let old = EntryAuthority::capture(&shared).unwrap();
    let (_other_dir, _, _, gate) = bound();
    shared.lock().unwrap().bind_entry_authority(gate).unwrap();
    assert_eq!(
        old.check_target(&shared.lock().unwrap()),
        Err("permission_denied".into())
    );
}
