//! Installed hosted router-service with the upper-layer Store composition.
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() == 2 && args[0] == "--router-service" {
        if coglet_runtime::router_service::run_with_composition(
            &args[1],
            Some(std::sync::Arc::new(
                coglet_hub::installed_work::Host::default(),
            )),
        )
        .map_err(|error| eprintln!("fixture-only composition diagnostic: {error}"))
        .is_ok()
        {
            return;
        }
        eprintln!("installed Work router-service refused");
        std::process::exit(1);
    }
    eprintln!("usage: work-installed-host --router-service PROTECTED_CONFIG");
    std::process::exit(2);
}
