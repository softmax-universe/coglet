//! Installed browser host; the managed receiver has a distinct binary target.
fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && args[0] == "--features" {
        println!(
            "{{\"browser_installed_host\":true,\"native_engine\":\"wamr\",\"browser_provider_native\":true,\"control_fd\":5,\"surface_fd\":6,\"administrator_fd\":7,\"max_lifetime_ms\":30000}}"
        );
        return;
    }
    #[cfg(unix)]
    if args.len() == 2 && args[0] == "--config" {
        // Blocking DNS/recovery cannot be cancelled by dropping an async future.
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(31));
            std::process::exit(1);
        });
        if coglet_hub::browser_process::run(std::path::Path::new(&args[1])).is_ok() {
            return;
        }
        eprintln!("installed browser host refused");
        std::process::exit(1);
    }
    eprintln!("usage: browser-installed-host --features | --config PROTECTED_CONFIG");
    std::process::exit(2);
}
