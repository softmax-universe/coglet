//! Opt-in phase-1 WAMR/runtime measurement, not a performance budget.
//! cargo run --locked -p coglet-runtime --features native-engine \
//!   --example step_cost_probe -- --out samples.jsonl --warmup 20 --steps 100 --rate-hz 10
//! Internal phases are unavailable through public APIs: phases_ns is empty.

#[cfg(feature = "native-engine")]
mod step_cost_support;

#[cfg(feature = "native-engine")]
fn main() {
    // Bound the entire executable, including preparation/replay and blocked I/O.
    // A deadline abort deliberately leaves any already-written samples partial.
    let (done, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        if matches!(
            wait.recv_timeout(std::time::Duration::from_secs(120)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ) {
            eprintln!("step_cost_probe: 120 second deadline exceeded; output is partial");
            std::process::exit(124);
        }
    });
    let result = step_cost_support::run();
    let _ = done.send(());
    if let Err(error) = result {
        eprintln!("step_cost_probe: {error}");
        std::process::exit(1);
    }
}

#[cfg(not(feature = "native-engine"))]
fn main() {
    eprintln!("step_cost_probe requires --features native-engine");
    std::process::exit(2);
}
