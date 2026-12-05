//! Bundled app-owned runtime. The managed cogletd entry point is separate.
#[cfg(unix)]
mod control;
#[cfg(unix)]
mod service;

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if matches!(args.as_slice(), [flag] if flag == "--features") {
        println!("engine=wamr app-runtime=1");
        return;
    }
    #[cfg(unix)]
    if let Err(error) = run(&args) {
        eprintln!("Softmax runtime: {error}");
        std::process::exit(1);
    }
    #[cfg(not(unix))]
    std::process::exit(1);
}

#[cfg(unix)]
fn run(args: &[String]) -> Result<(), String> {
    // Install before service initialization, Security IPC, or any thread spawn.
    #[cfg(target_os = "macos")]
    let custody = coglet_runtime::mcp_connector::install_process_custody()?;
    let stream = control::inherited_socket()?;
    let app = service::open(args)?;
    for listener in app.listeners {
        std::thread::Builder::new()
            .name("app-surface".into())
            .spawn(move || {
                loop {
                    if let Err(error) = listener.serve_one() {
                        eprintln!("surface connection: {error}");
                    }
                }
            })
            .map_err(|e| e.to_string())?;
    }
    control::serve(
        stream,
        app.service,
        app.catalog,
        app.mcp_binding,
        #[cfg(target_os = "macos")]
        &custody,
    )
}
