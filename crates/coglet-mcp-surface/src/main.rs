//! Supervisor-launched MCP surface. Running it is the opt-in: it dials a
//! runtime `SurfaceListener` whose `SurfaceBinding` names this surface.
#[cfg(unix)]
mod run {
    use coglet_mcp_surface::{McpBackend, ProtectedPaths, config::Config, surface_config};
    use coglet_surface_rust::{Surface, transport::SocketConnection};
    use std::io::Write;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    const USAGE: &str = "coglet-mcp-surface --config FILE --socket PATH --runtime-uid UID \
        --surface ID --coglet ID --state DIR [--kill-file PATH] [--grant-seconds N] \
        [--approve-writes-at-terminal] [--reset-kill]";

    static STOP: AtomicBool = AtomicBool::new(false);
    extern "C" fn stop(_: libc::c_int) {
        STOP.store(true, Ordering::SeqCst);
    }

    pub fn main() -> Result<(), String> {
        // No process of this user may trace the adapter or read its memory,
        // where the bearer tokens are.
        #[cfg(target_os = "linux")]
        // SAFETY: this prctl takes plain integers.
        if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
            return Err("cannot make the process undumpable".into());
        }
        let mut values = std::collections::BTreeMap::new();
        let (mut terminal, mut reset) = (false, false);
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--approve-writes-at-terminal" => terminal = true,
                "--reset-kill" => reset = true,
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
        let kill_file = values.get("--kill-file").map(PathBuf::from);
        let path = |name: &str| values.get(name).map(PathBuf::from);
        let protected = ProtectedPaths {
            config_file: path("--config"),
            state_dir: path("--state"),
            kill_file: kill_file.clone(),
            socket_path: path("--socket"),
        };
        let servers = Config::load_with(&PathBuf::from(value("--config")?), &protected)?;
        let backend = McpBackend::with_protected(servers, protected, terminal)?;
        // Every exit path below closes the backend, which ends the workers.
        let serve = || -> Result<(), String> {
            let mut surface =
                Surface::open(config, &PathBuf::from(value("--state")?), backend.clone())?;
            if reset {
                surface.reset_kill()?;
            }
            let kill = surface.kill_switch();
            let handler = stop as extern "C" fn(libc::c_int) as libc::sighandler_t;
            // SAFETY: the handler only stores an atomic.
            unsafe {
                libc::signal(libc::SIGINT, handler);
                libc::signal(libc::SIGTERM, handler);
            }
            let socket = PathBuf::from(value("--socket")?);
            SocketConnection::connect(&socket, uid, surface, 0).and_then(|mut link| {
                let grant = Duration::from_secs(seconds);
                let (mut started, mut ended) = (None, false);
                link.serve(|| {
                    // The first call comes after `serve` has started the
                    // surface clock, so this is never before the grant ends.
                    if !ended && started.get_or_insert_with(Instant::now).elapsed() >= grant {
                        ended = true;
                        // A closed stderr must not end the adapter.
                        let _ = writeln!(
                            std::io::stderr(),
                            "coglet-mcp-surface: the grant has ended (--grant-seconds {seconds}): \
                             every MCP call is now refused; restart the adapter for a new grant"
                        );
                    }
                    if kill_file
                        .as_ref()
                        .is_some_and(|p| p.try_exists().unwrap_or(true))
                    {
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
