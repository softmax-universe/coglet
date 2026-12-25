//! Supervisor-launched MCP surface. Running it is the opt-in: it dials a
//! runtime `SurfaceListener` whose `SurfaceBinding` names this surface.
#[cfg(unix)]
mod run {
    use coglet_mcp_surface::{McpBackend, config::Config, surface_config};
    use coglet_surface_rust::{Surface, transport::SocketConnection};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};

    const USAGE: &str = "coglet-mcp-surface --config FILE --socket PATH --runtime-uid UID \
        --surface ID --coglet ID --state DIR [--kill-file PATH] [--grant-seconds N] \
        [--approve-writes-at-terminal] [--allow-unsandboxed-stdio] [--reset-kill]";

    static STOP: AtomicBool = AtomicBool::new(false);
    extern "C" fn stop(_: libc::c_int) {
        STOP.store(true, Ordering::SeqCst);
    }

    pub fn main() -> Result<(), String> {
        let mut values = std::collections::BTreeMap::new();
        let (mut terminal, mut reset, mut unsandboxed) = (false, false, false);
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--approve-writes-at-terminal" => terminal = true,
                "--reset-kill" => reset = true,
                "--allow-unsandboxed-stdio" => unsandboxed = true,
                "--config" | "--socket" | "--runtime-uid" | "--surface" | "--coglet"
                | "--state" | "--kill-file" | "--grant-seconds" => {
                    values.insert(arg, args.next().ok_or(USAGE)?);
                }
                _ => return Err(USAGE.into()),
            }
        }
        let value = |name: &str| values.get(name).ok_or(USAGE);
        let uid: u32 = value("--runtime-uid")?.parse().map_err(|_| USAGE)?;
        let seconds: u64 = values
            .get("--grant-seconds")
            .map_or(Ok(86_400), |s| s.parse())
            .map_err(|_| USAGE)?;
        let expires = seconds.checked_mul(1_000_000).ok_or(USAGE)?;
        let config = surface_config(value("--surface")?, value("--coglet")?, expires)?;
        let servers = Config::load(&PathBuf::from(value("--config")?))?;
        servers.require_stdio_opt_in(unsandboxed)?;
        let backend = if terminal {
            McpBackend::with_terminal_approval(servers)?
        } else {
            McpBackend::new(servers)?
        };
        // Every exit path below closes the backend, which reaps the servers.
        let serve = || -> Result<(), String> {
            let mut surface =
                Surface::open(config, &PathBuf::from(value("--state")?), backend.clone())?;
            if reset {
                surface.reset_kill()?;
            }
            let kill = surface.kill_switch();
            let kill_file = values.get("--kill-file").map(PathBuf::from);
            let handler = stop as extern "C" fn(libc::c_int) as libc::sighandler_t;
            // SAFETY: the handler only stores an atomic.
            unsafe {
                libc::signal(libc::SIGINT, handler);
                libc::signal(libc::SIGTERM, handler);
            }
            let socket = PathBuf::from(value("--socket")?);
            SocketConnection::connect(&socket, uid, surface, 0).and_then(|mut link| {
                link.serve(|| {
                    if kill_file.as_ref().is_some_and(|p| p.exists()) {
                        kill.trigger("operator kill file");
                    }
                    STOP.load(Ordering::SeqCst)
                })
            })
        };
        let result = serve();
        backend.close();
        result
    }
}

fn main() -> std::process::ExitCode {
    #[cfg(unix)]
    let result = run::main();
    #[cfg(not(unix))]
    let result: Result<(), String> = Err("coglet-mcp-surface needs a Unix host".into());
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("coglet-mcp-surface: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
