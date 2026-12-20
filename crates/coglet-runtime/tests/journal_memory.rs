//! Issue #1231: live heap retained per step must follow what the step changed,
//! not the size of the coglet's file tree. Measured with a counting allocator
//! (deterministic live bytes, not resident memory), so this binary holds
//! exactly one test and drives the service through its public API only.
use coglet_runtime::{DurableStore, MockEngine, RuntimeService, cbor, digest};
use serde_json::{Value, json};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};

struct Counting;
static LIVE: AtomicIsize = AtomicIsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(layout.size() as isize, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size() as isize, Ordering::Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        LIVE.fetch_add(
            new_size as isize - layout.size() as isize,
            Ordering::Relaxed,
        );
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const CODE_BYTES: usize = 1024 * 1024;
const WARMUP: u64 = 4;
const STEPS: u64 = 24;

#[test]
fn steps_over_a_large_file_tree_do_not_retain_a_copy_of_it_each() {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    // 1 MiB of code is 2 MiB of hex in every snapshot of the file tree.
    let code = "ab".repeat(CODE_BYTES);
    setup["initial_files"]["/code/bin/step.wasm"] = json!(code);
    let raw = hex::decode(
        setup["initial_files"]["/code/build/provenance.cbor"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let mut provenance: Value = coglet_types::decode_profile(&raw)
        .unwrap()
        .deserialized()
        .unwrap();
    provenance["rewritten_sha256"] = json!(digest(&vec![0xab; CODE_BYTES]));
    setup["initial_files"]["/code/build/provenance.cbor"] =
        json!(hex::encode(cbor(&provenance).unwrap()));
    let tree = code.len() as isize;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let mut service = RuntimeService::open(&path, &setup, 512).unwrap();
    let step = |service: &mut RuntimeService, n: u64| {
        let mut event = setup["inputs"]["events"][0].clone();
        event["seq"] = json!(n);
        event["correlation_id"] = json!(format!("{n:032x}"));
        service.enqueue(event).unwrap();
        let result = service
            .run_next(
                &setup["inputs"],
                &mut MockEngine::new(setup["guest_script"].clone()),
            )
            .unwrap()
            .unwrap();
        assert_eq!(result["journal"]["status"], "committed");
        assert_eq!(
            result["journal"]["output_files"]["/code/bin/step.wasm"],
            code
        );
    };
    for n in 0..WARMUP {
        step(&mut service, n);
    }
    let before = LIVE.load(Ordering::Relaxed);
    for n in WARMUP..WARMUP + STEPS {
        step(&mut service, n);
    }
    let per_step = (LIVE.load(Ordering::Relaxed) - before) / STEPS as isize;
    println!("live heap per step: {per_step} bytes; file tree hex: {tree} bytes");
    assert!(
        per_step < tree / 8,
        "each step retained {per_step} live bytes for a {tree}-byte file tree"
    );

    // The compact history is the same history: every record is still served
    // whole, and a reopened WAL reconstructs identical records.
    let live = service.records().to_vec();
    assert_eq!(live.len() as u64, WARMUP + STEPS);
    for record in &live {
        assert_eq!(record["input_files"]["/code/bin/step.wasm"], code);
        assert_eq!(record["output_files"]["/code/bin/step.wasm"], code);
    }
    drop(service);
    let reopened = RuntimeService::open(&path, &setup, 512).unwrap();
    assert_eq!(reopened.records(), live);
    drop(reopened);
    // The exported ABI journal is the exact deterministic CBOR of each record.
    let store = DurableStore::open(&path).unwrap();
    assert_eq!(store.records(), live);
    let mut exported = Vec::new();
    store.export_journal(&mut exported).unwrap();
    let mut expected = Vec::new();
    for record in &live {
        let raw = cbor(record).unwrap();
        expected.extend((raw.len() as u32).to_be_bytes());
        expected.extend(raw);
    }
    assert!(exported == expected, "exported journal bytes changed");
}
