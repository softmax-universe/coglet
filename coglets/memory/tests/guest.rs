use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use coglet_memory::index::{INDEX_VERSION, Index, IndexedRecord, Origin, Provenance};
use coglet_memory_guest::{CANDIDATES, SEED, STATE, wake};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const SOURCE: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
#[derive(Default, Clone)]
struct Overlay {
    files: BTreeMap<String, Vec<u8>>,
    reads: Vec<String>,
    writes: Vec<String>,
    fail_output: bool,
}
impl Host for Overlay {
    fn call(&mut self, _: Operation, _: &[u8]) -> i32 {
        panic!("no host effects/logs")
    }
    fn read_file_range(
        &mut self,
        p: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        self.reads.push(p.into());
        Ok(self.files.get(p).map(|bytes| {
            bytes
                .get(offset as usize..)
                .unwrap_or_default()
                .iter()
                .take(limit)
                .copied()
                .collect()
        }))
    }
    fn read_file(&mut self, p: &str) -> Result<Option<Vec<u8>>, HostError> {
        self.reads.push(p.into());
        Ok(self.files.get(p).cloned())
    }
    fn write_file(&mut self, p: &str, b: &[u8]) -> Result<(), HostError> {
        assert!([STATE, CANDIDATES].contains(&p));
        self.writes.push(p.into());
        if p == CANDIDATES && self.fail_output {
            return Err(HostError::ResourceExhausted);
        }
        self.files.insert(p.into(), b.to_vec());
        Ok(())
    }
}
fn record(id: &str, origin: Origin) -> IndexedRecord {
    IndexedRecord {
        id: id.into(),
        text: "synthetic blue moon".into(),
        revision: 1,
        provenance: Provenance {
            origin,
            source_id: "synthetic-source".into(),
            source_generation: 1,
            owner_principal: "synthetic-owner".into(),
            scope: "synthetic-scope".into(),
        },
    }
}
fn host() -> Overlay {
    let mut h = Overlay::default();
    h.files.insert(
        SEED.into(),
        Index::build(INDEX_VERSION, vec![record("imported", Origin::Imported)])
            .unwrap()
            .encode()
            .unwrap(),
    );
    h
}
fn inbox(h: &mut Overlay, n: u64, command: Value) -> Event {
    let id = format!("{n:032x}");
    let e = json!({"source":SOURCE,"seq":n,"logical_time":n,"kind":"memory.command","payload":command,"correlation_id":id});
    let row = json!({"index":n,"id":id,"sender":SOURCE,"event":e});
    let bytes = h.files.entry("/data/inbox.jsonl".into()).or_default();
    bytes.extend(serde_json::to_vec(&row).unwrap());
    bytes.push(b'\n');
    serde_json::from_value(json!({"source":SOURCE,"seq":n,"logical_time":n,"kind":"runtime.inbox","payload":{"index":n,"id":id},"correlation_id":id})).unwrap()
}
fn run(h: &mut Overlay, events: &[Event]) -> Result<(), HostError> {
    // Ordinary transactional overlay: failed guest steps never publish staged writes.
    let mut staged = h.clone();
    let result = wake(&mut Context::new(&mut staged, 0, 0, 0), events);
    if result.is_ok() {
        *h = staged;
    }
    result
}
fn query() -> Value {
    json!({"version":1,"command":{"op":"query","text":"MOON blue","limit":8}})
}
fn write(r: IndexedRecord, expected: Option<u64>) -> Value {
    json!({"version":1,"command":{"op":"write","record":r,"expected_revision":expected}})
}
#[test]
fn memory_guest_import_query_candidates_only_and_fixed_paths() {
    let mut h = host();
    let e = inbox(&mut h, 0, query());
    run(&mut h, &[e]).unwrap();
    let out: Value = serde_json::from_slice(&h.files[CANDIDATES]).unwrap();
    assert_eq!(
        out["replies"][0]["candidates"],
        json!([{"id":"imported","revision":1}])
    );
    assert!(
        !String::from_utf8(h.files[CANDIDATES].clone())
            .unwrap()
            .contains("synthetic")
    );
    assert!(
        h.reads
            .iter()
            .all(|p| [SEED, STATE, CANDIDATES, "/data/inbox.jsonl"].contains(&p.as_str()))
    );
    assert_eq!(h.writes, vec![STATE, CANDIDATES]);
}
#[test]
fn memory_guest_local_write_persists_and_duplicate_wake_is_noop() {
    let mut h = host();
    let e = inbox(&mut h, 0, write(record("local", Origin::Local), None));
    run(&mut h, std::slice::from_ref(&e)).unwrap();
    let committed = h.files.clone();
    run(&mut h, &[e]).unwrap();
    assert_eq!(h.files, committed);
    let e = inbox(&mut h, 1, query());
    run(&mut h, &[e]).unwrap();
    let out: Value = serde_json::from_slice(&h.files[CANDIDATES]).unwrap();
    assert_eq!(
        out["replies"][0]["candidates"],
        json!([{"id":"imported","revision":1},{"id":"local","revision":1}])
    );
}
#[test]
fn memory_guest_imported_and_local_provenance_are_immutable() {
    let mut h = host();
    let e = inbox(&mut h, 0, write(record("imported", Origin::Local), None));
    assert!(run(&mut h, &[e]).is_err());
    assert!(!h.files.contains_key(STATE));
    let mut h = host();
    let e = inbox(&mut h, 0, write(record("local", Origin::Local), None));
    run(&mut h, &[e]).unwrap();
    let mut r = record("local", Origin::Local);
    r.revision = 2;
    r.provenance.scope = "changed".into();
    let e = inbox(&mut h, 1, write(r, Some(1)));
    let before = h.files.clone();
    assert!(run(&mut h, &[e]).is_err());
    assert_eq!(before, h.files);
}
#[test]
fn memory_guest_batch_invalid_command_stages_nothing() {
    let mut h = host();
    let a = inbox(&mut h, 0, write(record("local", Origin::Local), None));
    let b = inbox(
        &mut h,
        1,
        json!({"version":1,"command":{"op":"query","text":"blue","limit":9}}),
    );
    assert!(wake(&mut Context::new(&mut h, 0, 0, 0), &[a, b]).is_err());
    assert!(h.writes.is_empty());
}
#[test]
fn memory_guest_denies_paths_versions_arrays_and_unbound_wakes() {
    for command in [
        json!({"version":2,"command":{"op":"query","text":"blue","limit":1}}),
        json!({"version":1,"command":{"op":"query","text":"blue","limit":1,"path":"/logs/leak"}}),
        json!([1,{"op":"query","text":"blue","limit":1}]),
        json!({"version":1,"command":["query","blue",1]}),
    ] {
        let mut h = host();
        let e = inbox(&mut h, 0, command);
        assert!(run(&mut h, &[e]).is_err());
    }
    let mut h = host();
    let mut e = inbox(&mut h, 0, query());
    e.correlation_id = "ffffffffffffffffffffffffffffffff".into();
    assert!(run(&mut h, &[e]).is_err());
    let mut h = host();
    let mut e = inbox(&mut h, 0, query());
    e.kind = "memory.command".into();
    assert!(run(&mut h, &[e]).is_err());
}
#[test]
fn memory_guest_host_write_failure_rolls_back_and_replay_is_deterministic() {
    let mut h = host();
    let e = inbox(&mut h, 0, query());
    let before = h.files.clone();
    h.fail_output = true;
    assert!(run(&mut h, std::slice::from_ref(&e)).is_err());
    assert_eq!(h.files, before);
    h.fail_output = false;
    let mut replay = h.clone();
    run(&mut h, std::slice::from_ref(&e)).unwrap();
    run(&mut replay, &[e]).unwrap();
    assert_eq!(h.files, replay.files);
}
#[test]
fn memory_guest_refuses_local_seed_and_corrupt_snapshot() {
    let mut h = host();
    h.files.insert(
        SEED.into(),
        Index::build(1, vec![record("x", Origin::Local)])
            .unwrap()
            .encode()
            .unwrap(),
    );
    let e = inbox(&mut h, 0, query());
    assert!(run(&mut h, &[e]).is_err());
    let mut h = host();
    h.files.insert(STATE.into(), b"{}".to_vec());
    let e = inbox(&mut h, 0, query());
    assert!(run(&mut h, &[e]).is_err());
}
#[test]
fn memory_guest_lifetime_inbox_exceeds_one_mib_without_losing_unread_commands() {
    let mut h = host();
    let mut wakes = Vec::new();
    // Valid commands pad query whitespace while staying within the query cap.
    let command = json!({"version":1,"command":{"op":"query","text":format!("blue moon{}", " ".repeat(3500)),"limit":8}});
    for n in 0..300 {
        wakes.push(inbox(&mut h, n, command.clone()));
    }
    assert!(h.files["/data/inbox.jsonl"].len() > 1024 * 1024);
    let retained = h.files["/data/inbox.jsonl"].clone();
    for batch in wakes.chunks(16) {
        run(&mut h, batch).unwrap();
    }
    assert_eq!(
        serde_json::from_slice::<Value>(&h.files[STATE]).unwrap()["next_index"],
        300
    );
    let before = h.files[STATE].clone();
    run(&mut h, &wakes[299..]).unwrap();
    assert_eq!(h.files[STATE], before);
    assert_eq!(h.files["/data/inbox.jsonl"], retained);
    let next = inbox(&mut h, 300, query());
    run(&mut h, &[next]).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&h.files[STATE]).unwrap()["next_index"],
        301
    );
}
