//! Issue #1231: live heap retained per step must follow what the step changed,
//! not the size of the coglet's file tree. Measured with a counting allocator
//! (deterministic live bytes, not resident memory), so this binary holds
//! exactly one test and drives the service through its public API only.
use coglet_runtime::{RuntimeService, cbor, digest};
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

#[test]
fn a_hundred_disposable_guests_release_exported_bootstrap_encodings() {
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
    let before = LIVE.load(Ordering::Relaxed);
    let mut guests = Vec::new();
    for _ in 0..100 {
        let mut service = RuntimeService::open_disposable(
            None,
            &setup,
            512,
            coglet_runtime::TrustedExtensionCatalog::without_artifact(
                coglet_runtime::ContractProfile::Surface01,
            ),
        )
        .unwrap();
        // The host's durable commit owns the bytes now; the runtime must not
        // retain a second frame buffer (or a spill/WAL backing file).
        drop(service.take_store_frames().unwrap());
        let mut exported = Vec::new();
        service.export_store_frames(&mut exported).unwrap();
        assert!(exported.is_empty());
        guests.push(service);
    }
    let retained = LIVE.load(Ordering::Relaxed) - before;
    println!("100 guests, 1 MiB code each: {retained} live heap bytes after frame handoff");
    // Current runtime/setup and committed JSON state still carry code. Bound
    // the incremental working-store cost: keeping the full bootstrap frames
    // in addition would add four further code-sized encodings per guest.
    assert!(
        retained < 100 * CODE_BYTES as isize * 22,
        "retained {retained}"
    );
    drop(guests);
    let after = LIVE.load(Ordering::Relaxed) - before;
    assert!(after < CODE_BYTES as isize, "guest heap leaked: {after}");
}
