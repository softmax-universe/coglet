use super::*;
use crate::RuntimeService;
use serde_json::json;

/// A store that is not a file: committed state and journal live in memory.
#[derive(Default)]
struct MemoryStore {
    state: Option<Value>,
    records: Vec<Value>,
    healthy: bool,
}

impl MemoryStore {
    fn new() -> Self {
        Self {
            healthy: true,
            ..Self::default()
        }
    }
}

impl StateStore for MemoryStore {
    fn is_healthy(&self) -> bool {
        self.healthy
    }
    fn state(&self) -> Option<&Value> {
        self.state.as_ref()
    }
    fn commit(&mut self, state: &Value, record: Option<&Value>) -> Result<()> {
        self.state = Some(state.clone());
        self.records.extend(record.cloned());
        Ok(())
    }
    fn record_count(&self) -> usize {
        self.records.len()
    }
    fn records(&self) -> &[Value] {
        &self.records
    }
    fn export_journal(&self, output: &mut dyn Write) -> Result<()> {
        for record in &self.records {
            let raw = crate::cbor(record)?;
            output
                .write_all(&(raw.len() as u32).to_be_bytes())
                .and_then(|_| output.write_all(&raw))
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

fn setup() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone()
}

/// The generic surface, exercised through the trait object only.
fn through_trait(store: &mut dyn StateStore, state: &Value) -> Vec<u8> {
    assert!(store.is_healthy());
    assert!(store.state().is_none());
    store.commit(state, None).unwrap();
    assert_eq!(store.state(), Some(state));
    assert_eq!(store.record_count(), store.records().len());
    let mut exported = Vec::new();
    store.export_journal(&mut exported).unwrap();
    exported
}

#[test]
fn durable_store_and_memory_store_agree_through_the_trait() {
    let state = json!({"runtime":{"step":0}});
    let dir = tempfile::tempdir().unwrap();
    let mut durable = DurableStore::open(&dir.path().join("state.wal")).unwrap();
    let mut memory = MemoryStore::new();
    assert_eq!(
        through_trait(&mut durable, &state),
        through_trait(&mut memory, &state)
    );
    assert_eq!(
        StateStore::records(&durable).len(),
        StateStore::records(&memory).len()
    );
}

#[test]
fn runtime_service_opens_from_an_in_memory_store() {
    let setup = setup();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let service =
        RuntimeService::open_with_store(&MemoryStore::new(), &path, &setup, 32).unwrap();
    assert_eq!(service.queued(), 0);
    drop(service);
    // The service committed its bootstrap frame, so the WAL reopens as ordinary.
    assert!(RuntimeService::open(&path, &setup, 32).is_ok());
}

#[test]
fn open_with_store_refuses_unhealthy_and_historied_stores() {
    let setup = setup();
    let dir = tempfile::tempdir().unwrap();
    let mut unhealthy = MemoryStore::new();
    unhealthy.healthy = false;
    let refused =
        RuntimeService::open_with_store(&unhealthy, &dir.path().join("a.wal"), &setup, 32);
    assert!(refused.err().unwrap().contains("requires recovery"));
    let mut historied = MemoryStore::new();
    historied.records.push(json!({"step":0}));
    let refused =
        RuntimeService::open_with_store(&historied, &dir.path().join("b.wal"), &setup, 32);
    assert!(refused.err().unwrap().contains("reopening its WAL"));
    // A refusal never creates a WAL.
    assert!(!dir.path().join("a.wal").exists());
    assert!(!dir.path().join("b.wal").exists());
}
