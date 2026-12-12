//! Installed browser host and separately packaged managed receiver entry points.
fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && args[0] == "--features" {
        #[cfg(feature = "browser-router-receiver")]
        println!("engine=wamr device=true validator=coglet-runtime-git-validator");
        #[cfg(not(feature = "browser-router-receiver"))]
        println!(
            "{{\"browser_installed_host\":true,\"native_engine\":\"wamr\",\"browser_provider_native\":true,\"control_fd\":5,\"surface_fd\":6,\"administrator_fd\":7,\"max_lifetime_ms\":30000}}"
        );
        return;
    }
    #[cfg(all(unix, feature = "browser-router-receiver"))]
    if args.len() == 2 && args[0] == "--router-service" {
        if args[1]
            .to_str()
            .is_some_and(|path| coglet_runtime::router_service::run(path).is_ok())
        {
            return;
        }
        eprintln!("router receiver refused");
        std::process::exit(1);
    }
    #[cfg(unix)]
    if (!cfg!(feature = "browser-router-receiver") && args.len() == 2 && args[0] == "--config")
        || (cfg!(feature = "browser-router-receiver")
            && args.len() == 3
            && args[0] == "--remote-receiver")
    {
        // Bounded process custody as well as the library's installed deadline:
        // DNS, validator/recovery and Tokio blocking work cannot be cancelled by
        // dropping an async future. OS exit closes all original sockets; retained
        // 'starting'/'running' custody is recovered as uncertain, never replayed.
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(31));
            std::process::exit(1);
        });
        let path = std::path::Path::new(&args[1]);
        let result = if args[0] == "--config" {
            coglet_hub::browser_process::run(path)
        } else {
            coglet_hub::browser_process::run_receiver(path, std::path::Path::new(&args[2]))
        };
        if result.is_ok() {
            return;
        }
        eprintln!("installed browser host refused");
        std::process::exit(1);
    }
    #[cfg(feature = "browser-router-receiver")]
    eprintln!(
        "usage: coglet-router-receiver --features | --router-service RECEIVER | --remote-receiver RECEIVER ORIGINAL"
    );
    #[cfg(not(feature = "browser-router-receiver"))]
    eprintln!("usage: browser-installed-host --features | --config PROTECTED_CONFIG");
    std::process::exit(2);
}
