//! Optional finite installed browser host. Credentials are accepted only on stdin.
fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && args[0] == "--features" {
        println!(
            "{{\"browser_installed_host\":true,\"native_engine\":\"wamr\",\"browser_provider_native\":true,\"control_fd\":5,\"surface_fd\":6,\"administrator_fd\":7,\"max_lifetime_ms\":30000}}"
        );
        return;
    }
    #[cfg(unix)]
    if (args.len() == 2 && args[0] == "--config")
        || (args.len() == 3 && args[0] == "--remote-receiver")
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
    eprintln!("usage: browser-installed-host --features | --config PROTECTED_CONFIG | --remote-receiver RECEIVER ORIGINAL");
    std::process::exit(2);
}
