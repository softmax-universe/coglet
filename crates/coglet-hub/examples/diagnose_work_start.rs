fn main() {
    let args: Vec<_> = std::env::args().collect();
    let result = coglet_runtime::router_service::run_with_composition(&args[1], Some(std::sync::Arc::new(coglet_hub::installed_work::Host::default())));
    if let Err(error) = result { eprintln!("STARTUP_DIAGNOSTIC: {error}"); std::process::exit(1); }
}
