//! wasi-libc compares one byte at a time. The runtime compares a coglet's whole
//! snapshot, code included, several times in each step, and that was a quarter of it.

/// # Safety
/// As in C: both point to `len` readable bytes.
#[unsafe(no_mangle)]
unsafe extern "C" fn memcmp(a: *const u8, b: *const u8, len: usize) -> i32 {
    let mut at = 0;
    // SAFETY: `at + 8 <= len` in the first loop and `at < len` in the second.
    unsafe {
        while at + 8 <= len {
            let (x, y) = (a.add(at).cast::<u64>(), b.add(at).cast::<u64>());
            if x.read_unaligned() != y.read_unaligned() {
                break;
            }
            at += 8;
        }
        while at < len {
            let (x, y) = (*a.add(at), *b.add(at));
            if x != y {
                return i32::from(x) - i32::from(y);
            }
            at += 1;
        }
    }
    0
}
