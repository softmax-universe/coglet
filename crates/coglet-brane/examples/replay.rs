//! Test-only Engine ABI wrapper. Not an installed fast-loop coglet.
//!
//! On wasm32 this is `no_std` with a bump allocator and an aborting panic
//! handler: linking std's allocator/panic runtime on wasm32-wasip1 pulls in a
//! `clock_time_get` import that R3 transform admission refuses.
#![cfg_attr(target_arch = "wasm32", no_std)]
extern crate alloc;
#[path = "../tests/common/mod.rs"]
mod common;
use alloc::{boxed::Box, vec, vec::Vec};

#[cfg(target_arch = "wasm32")]
mod guest_runtime {
    use core::alloc::{GlobalAlloc, Layout};
    use core::arch::wasm32::{memory_grow, memory_size};
    use core::cell::Cell;

    const PAGE: usize = 65_536;
    /// Never frees: one handle call per fresh instance, bounded by --max-memory.
    struct Bump {
        next: Cell<usize>,
        end: Cell<usize>,
    }
    // SAFETY: wasm32 guests here are single-threaded.
    unsafe impl Sync for Bump {}
    unsafe impl GlobalAlloc for Bump {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            if self.end.get() == 0 {
                let top = memory_size(0) * PAGE;
                self.next.set(top);
                self.end.set(top);
            }
            let start = (self.next.get() + layout.align() - 1) & !(layout.align() - 1);
            let Some(stop) = start.checked_add(layout.size()) else {
                return core::ptr::null_mut();
            };
            if stop > self.end.get() {
                let pages = (stop - self.end.get()).div_ceil(PAGE);
                if memory_grow(0, pages) == usize::MAX {
                    return core::ptr::null_mut();
                }
                self.end.set(self.end.get() + pages * PAGE);
            }
            self.next.set(stop);
            start as *mut u8
        }
        unsafe fn dealloc(&self, _ptr: *mut u8, _layout: Layout) {}
    }
    #[global_allocator]
    static ALLOC: Bump = Bump {
        next: Cell::new(0),
        end: Cell::new(0),
    };
    #[panic_handler]
    fn panic(_: &core::panic::PanicInfo) -> ! {
        core::arch::wasm32::unreachable()
    }
}

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "coglet_v0")]
unsafe extern "C" {
    fn log(ptr: u32, len: u32) -> u32;
}

// Without std nothing links wasi-libc; its mem* routines need no imports.
#[cfg(target_arch = "wasm32")]
#[link(name = "c")]
unsafe extern "C" {}

/// The harness passes only an empty CBOR event array; the fixture ignores events.
#[unsafe(no_mangle)]
pub extern "C" fn abi_alloc(len: u32) -> u32 {
    // The one-shot harness instance owns the leaked event allocation.
    Box::into_raw(vec![0u8; len as usize].into_boxed_slice()) as *mut u8 as usize as u32
}

#[unsafe(no_mangle)]
pub extern "C" fn handle(_ptr: u32, _len: u32, _step: u64, _time: u64, _seed: u64) -> u32 {
    let words = common::trajectory();
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    #[cfg(target_arch = "wasm32")]
    // SAFETY: bytes remains alive during the synchronous, bounds-checked host log.
    unsafe {
        log(bytes.as_ptr() as u32, bytes.len() as u32);
    }
    #[cfg(not(target_arch = "wasm32"))]
    core::hint::black_box(bytes);
    0
}
