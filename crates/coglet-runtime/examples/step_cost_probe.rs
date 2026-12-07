//! Opt-in native WAMR probe. Observed wall times never become replay inputs.
#[cfg(feature = "native-engine")]
#[path = "step_cost_support/probe.rs"]
mod probe;

#[cfg(feature = "native-engine")]
fn main() -> anyhow::Result<()> {
    probe::main()
}
#[cfg(not(feature = "native-engine"))]
fn main() {
    eprintln!("step_cost_probe requires --features native-engine");
    std::process::exit(1);
}
