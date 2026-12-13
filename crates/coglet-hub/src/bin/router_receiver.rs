//! Managed receiver entry point, packaged separately from the browser host.
fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && args[0] == "--features" {
        println!("engine=wamr device=true validator=coglet-runtime-git-validator");
        return;
    }
    #[cfg(unix)]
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
    if args.len() == 3 && args[0] == "--remote-receiver" {
        // Preserve the finite process boundary around blocking DNS/recovery.
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(31));
            std::process::exit(1);
        });
        if coglet_hub::browser_process::run_receiver(
            std::path::Path::new(&args[1]),
            std::path::Path::new(&args[2]),
        )
        .is_ok()
        {
            return;
        }
        eprintln!("installed browser host refused");
        std::process::exit(1);
    }
    eprintln!(
        "usage: coglet-router-receiver --features | --router-service RECEIVER | --remote-receiver RECEIVER ORIGINAL"
    );
    std::process::exit(2);
}
