//! A service appends a journal record per step for as long as it runs, so what
//! it keeps in memory must not follow the number of steps. Measured with a
//! counting allocator, so this binary holds exactly one test.
use coglet_runtime::{MockEngine, RuntimeService};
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

const WARMUP: u64 = 32;
const STEPS: u64 = 400;
/// Room for the per-record handles, far below any whole record.
const PER_STEP: isize = 512;

fn live() -> isize {
    LIVE.load(Ordering::Relaxed)
}

#[test]
fn identical_steps_do_not_accumulate_records_in_memory() {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let mut service = RuntimeService::open(&path, &setup, 512).unwrap();
    let step = |service: &mut RuntimeService, n: u64| {
        let mut event = setup["inputs"]["events"][0].clone();
        event["seq"] = json!(n);
        event["correlation_id"] = json!(format!("{n:032x}"));
        service.enqueue(event).unwrap();
        let engine = &mut MockEngine::new(setup["guest_script"].clone());
        let result = service.run_next(&setup["inputs"], engine).unwrap().unwrap();
        assert_eq!(result["journal"]["status"], "committed");
        result["journal"].clone()
    };
    let mut first = Vec::new();
    for n in 0..WARMUP {
        first.push(step(&mut service, n));
    }
    let before = live();
    for n in WARMUP..WARMUP + STEPS {
        step(&mut service, n);
    }
    let per_step = (live() - before) / STEPS as isize;
    println!("live heap per step: {per_step} bytes");
    assert!(per_step < PER_STEP, "each step retained {per_step} bytes");

    // Older records are still served, exactly as committed.
    let records = service.records().to_vec();
    assert_eq!(records.len() as u64, WARMUP + STEPS);
    assert_eq!(records[..first.len()], first);
    drop(service);

    // A reopened service holds no more than the running one did.
    let closed = live();
    let reopened = RuntimeService::open(&path, &setup, 512).unwrap();
    let held = live() - closed;
    println!("reopened service holds {held} bytes");
    let history = serde_json::to_vec(&records).unwrap().len() as isize;
    assert!(held < history / 4, "reopened holds {held} of {history}");
    assert_eq!(reopened.records(), records);
}
