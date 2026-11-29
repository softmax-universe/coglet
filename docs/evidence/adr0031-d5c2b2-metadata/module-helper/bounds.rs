mod gitmodules;
use std::time::Instant;
fn run(label: &str, bytes: Vec<u8>, expected: bool) {
    let start = Instant::now();
    for _ in 0..5 { assert_eq!(gitmodules::check(&bytes), expected, "{label}"); }
    println!("{label}: bytes={} iterations=5 elapsed_us={}", bytes.len(), start.elapsed().as_micros());
}
fn main() {
    // A long retained header reused by many tiny entries must not be rescanned.
    for n in [100_000usize, 1_000_000, 4_000_000] {
        let mut s = b"[submodule \"".to_vec();
        s.extend(std::iter::repeat_n(b'x', 100_000)); s.extend_from_slice(b"\"]\n");
        for _ in 0..n { s.extend_from_slice(b"x\n"); }
        run("long-header-tiny-keys", s, true);
    }
    let mut s = b"[submodule \"x\"]\nx=".to_vec();
    s.extend(std::iter::repeat_n(b'x', 8_000_000)); s.extend_from_slice(b"\nupdate=!evil\n");
    run("long-value-then-danger", s, false);
    let mut s = b"[submodule \"x\"]\nurl=../".to_vec();
    for _ in 0..1_000_000 { s.extend_from_slice(b"./"); }
    s.extend_from_slice(b"/evil\n"); run("million-relative-components", s, false);
}
