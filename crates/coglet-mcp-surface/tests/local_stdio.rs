//! The shipped binary against `coglet-runtime`'s real `SurfaceListener`, with a
//! sandboxed local server. This test executable is also that server, so it has
//! its own `main` instead of the test harness.
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod linux {
    use coglet_runtime::socket::SurfaceListener;
    use coglet_runtime::{DurableStore, RuntimeService, SurfaceBinding};
    use serde_json::{Value, json};
    use std::io::{BufRead, Write};
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    const C: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const S: &str = "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const ACCOUNTS: &str = "8888888888888888888888888888888a";

    fn errno(result: i64) -> i32 {
        if result < 0 {
            std::io::Error::last_os_error().raw_os_error().unwrap()
        } else {
            0
        }
    }

    fn io<T>(result: std::io::Result<T>) -> i32 {
        result.err().map_or(0, |e| e.raw_os_error().unwrap())
    }

    /// What the sandboxed server can do: the `errno` of each attempt.
    fn probe() -> Value {
        let var = |name: &str| PathBuf::from(std::env::var(name).unwrap());
        let (config, pins, data) = (var("CONFIG"), var("PINS"), var("DATA"));
        let name = std::ffi::CString::new(pins.to_str().unwrap()).unwrap();
        // SAFETY: system calls on plain integers and a NUL-terminated path.
        unsafe {
            let parent = libc::getppid();
            let thread = libc::syscall(libc::SYS_gettid);
            let mut limit: libc::rlimit = std::mem::zeroed();
            let mut pair = [0; 2];
            json!({
                "refused": {
                    "read_config": io(std::fs::File::open(&config)),
                    "read_pins": io(std::fs::File::open(&pins)),
                    "truncate_pins": errno(libc::truncate(name.as_ptr(), 0).into()),
                    "chmod_pins": errno(libc::chmod(name.as_ptr(), 0o666).into()),
                    "create_beside_pins": io(std::fs::File::create(pins.with_extension("new"))),
                    "read_parent": io(std::fs::File::open(format!("/proc/{parent}/environ"))),
                    "kill_parent": errno(libc::kill(parent, 0).into()),
                    "ptrace_parent": errno(libc::ptrace(libc::PTRACE_ATTACH, parent, 0, 0)),
                    "limit_parent": errno(
                        libc::prlimit(parent, libc::RLIMIT_NOFILE, std::ptr::null(), &mut limit)
                            .into(),
                    ),
                    "own_session": errno(libc::setsid().into()),
                    "own_group": errno(libc::setpgid(0, 0).into()),
                    "unix_socket": errno(libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0).into()),
                    "datagram_pair": errno(
                        libc::socketpair(libc::AF_UNIX, libc::SOCK_DGRAM, 0, pair.as_mut_ptr())
                            .into(),
                    ),
                    "own_signals": errno(libc::fcntl(1, libc::F_SETOWN, parent).into()),
                },
                "allowed": {
                    "signal_self": errno(
                        libc::syscall(libc::SYS_tgkill, libc::getpid(), thread, 0),
                    ),
                    "own_limit": errno(
                        libc::prlimit(0, libc::RLIMIT_NOFILE, std::ptr::null(), &mut limit).into(),
                    ),
                    "stream_pair": errno(
                        libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, pair.as_mut_ptr())
                            .into(),
                    ),
                    "write_data": io(std::fs::write(data.join("out"), "x")),
                },
                "variables": std::env::vars().map(|(name, _)| name).collect::<Vec<_>>(),
            })
        }
    }

    /// The MCP server the adapter launches. It records its pid at launch.
    pub fn serve() {
        let data = PathBuf::from(std::env::var("DATA").unwrap());
        std::fs::write(data.join("pid"), std::process::id().to_string()).unwrap();
        for line in std::io::stdin().lock().lines() {
            let message: Value = serde_json::from_str(&line.unwrap()).unwrap();
            let tool = |name| json!({"name": name, "inputSchema": {"type": "object"}});
            let result = match message["method"].as_str().unwrap() {
                "initialize" => json!({}),
                "tools/list" => json!({"tools": [tool("probe"), tool("peek"), tool("drift")]}),
                "tools/call" => {
                    json!({"content": [{"type": "text", "text": probe().to_string()}]})
                }
                _ => continue,
            };
            let reply = json!({"jsonrpc": "2.0", "id": message["id"], "result": result});
            println!("{reply}");
            std::io::stdout().flush().unwrap();
        }
    }

    /// Where this executable's loader and libraries are, for a host that keeps
    /// them outside the system directories the sandbox already grants.
    fn libraries() -> Vec<PathBuf> {
        let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
        let dirs: std::collections::BTreeSet<_> = maps
            .lines()
            .filter_map(|line| Path::new(&line[line.find('/')?..]).parent())
            .filter(|dir| dir.to_str().is_some_and(|d| d.contains("/lib")))
            .filter(|dir| !dir.starts_with("/lib") && !dir.starts_with("/usr/lib"))
            .filter(|dir| !dir.starts_with(std::env::temp_dir()))
            .map(Path::to_path_buf)
            .collect();
        dirs.into_iter().collect()
    }

    struct Adapter(Child);
    impl Drop for Adapter {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn private(path: &Path, value: &Value) {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .unwrap();
        file.write_all(value.to_string().as_bytes()).unwrap();
    }

    fn wait(what: &str, mut done: impl FnMut() -> bool) {
        let until = Instant::now() + Duration::from_secs(15);
        while !done() {
            assert!(Instant::now() < until, "timeout: {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn id(n: usize) -> String {
        format!("{n:032x}")
    }

    fn setup(actions: &[Value]) -> Value {
        let cases: Value =
            serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
        let mut s = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "no-effects")
            .unwrap()["steps"][0]["send"]
            .clone();
        s["manifest"]["id"] = json!(C);
        s["contract_profile"] = json!("surface-0.2");
        s["initial_actions"] = json!(actions);
        s["initial_effect_ids"]["actions"] =
            json!(actions.iter().map(|a| a["id"].clone()).collect::<Vec<_>>());
        s["supervisor_reads"] = json!([{"surface": S, "coglet": C, "operation": "mcp.accounts",
            "args": {}, "correlation_id": ACCOUNTS, "timeout_us": 5_000_000}]);
        s
    }

    /// A directory with a config for this executable as a local server.
    struct Env {
        dir: tempfile::TempDir,
    }

    impl Env {
        fn new() -> Self {
            let env = Self {
                dir: tempfile::tempdir().unwrap(),
            };
            for name in ["cfg", "pins", "data", "stop"] {
                std::fs::create_dir(env.path(name)).unwrap();
            }
            let server = env.path("server");
            std::fs::copy(std::env::current_exe().unwrap(), &server).unwrap();
            std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();
            let digest = coglet_mcp_surface::schema::digest(&json!({"type": "object"}));
            let pin = |tool, digest: &str| {
                json!({"server": "s", "tool": tool,
                "schema_sha256": digest, "effect": "read", "approval": "none"})
            };
            private(
                &env.path("pins/s.json"),
                &json!({"pins": [pin("probe", &digest), pin("drift", &"0".repeat(64))]}),
            );
            private(
                &env.path("cfg/mcp.json"),
                &json!({"servers": [{"server": "s", "pins": env.path("pins/s.json"),
                    "transport": {"kind": "local_stdio", "command": server,
                        "allow_read": libraries(),
                        "allow_write": [env.path("data")],
                        "env": {"COGLET_MCP_STDIO_FIXTURE": "1", "DATA": env.path("data"),
                            "CONFIG": env.path("cfg/mcp.json"),
                            "PINS": env.path("pins/s.json")}}}]}),
            );
            env
        }

        fn path(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }

        /// The launched server's `/proc` entry, which lasts until it is reaped.
        fn server(&self) -> Option<PathBuf> {
            let pid = std::fs::read_to_string(self.path("data/pid")).ok()?;
            pid.parse::<u32>()
                .ok()
                .map(|pid| format!("/proc/{pid}").into())
        }

        /// Run the adapter on a fresh runtime while `during` looks at it.
        fn run(&self, actions: &[Value], during: impl FnOnce(&dyn Fn() -> Value, u32)) {
            let service = RuntimeService::open_with_catalog(
                &self.path("state.wal"),
                &setup(actions),
                128,
                coglet_mcp_surface::catalog().unwrap(),
            )
            .unwrap();
            let service = Arc::new(Mutex::new(service));
            // SAFETY: geteuid has no preconditions.
            let uid = unsafe { libc::geteuid() };
            let socket = self.path("sock/control");
            let binding = SurfaceBinding::new(S.into(), vec![C.into()]).unwrap();
            let listener = SurfaceListener::bind(&socket, uid, binding)
                .unwrap()
                .with_service(service.clone())
                .unwrap();
            let server = std::thread::spawn(move || listener.serve_one());
            let adapter = Adapter(
                Command::new(env!("CARGO_BIN_EXE_coglet-mcp-surface"))
                    .arg("--config")
                    .arg(self.path("cfg/mcp.json"))
                    .arg("--socket")
                    .arg(&socket)
                    .arg("--state")
                    .arg(self.path("surface"))
                    .arg("--kill-file")
                    .arg(self.path("stop/kill"))
                    .args(["--runtime-uid", &uid.to_string()])
                    .args(["--surface", S, "--coglet", C])
                    .stderr(Stdio::inherit())
                    .spawn()
                    .unwrap(),
            );
            let state = || {
                // Held so that the log is not copied in the middle of a write.
                let _service = service.lock().unwrap();
                std::fs::copy(self.path("state.wal"), self.path("snapshot.wal")).unwrap();
                let store = DurableStore::open(&self.path("snapshot.wal")).unwrap();
                store.state().unwrap().clone()
            };
            during(&state, adapter.0.id());
            drop(adapter);
            let _ = server.join().unwrap();
        }
    }

    pub fn a_pinned_call_runs_in_a_sandbox() {
        let env = Env::new();
        let call = |n, tool| {
            json!({"coglet": C, "id": id(n), "capability": "mcp.call",
                "args": {"server": "s", "tool": tool, "args_json": "{}"},
                "deadline": 50_000_000, "correlation_id": id(n + 100)})
        };
        let actions = [call(1, "probe"), call(2, "peek"), call(3, "drift")];
        env.run(&actions, |state, adapter| {
            let finished = |s: &Value, n| {
                let d = &s["dispatches"][id(n)];
                d["outcome"].is_object() || d["accept"]["accepted"] == false
            };
            wait("the calls", || {
                let s = state();
                (1..=3).all(|n| finished(&s, n))
            });
            let state = state();
            let outcome = &state["dispatches"][id(1)]["outcome"];
            assert_eq!(outcome["status"], "succeeded", "{outcome:#}");
            for n in [2, 3] {
                let d = &state["dispatches"][id(n)];
                let error = if d["outcome"].is_object() {
                    &d["outcome"]["error"]
                } else {
                    &d["accept"]["error"]
                };
                assert_eq!(error["code"], "permission_denied", "{n}: {d:#}");
            }
            let accounts = &state["supervisor_reads"][ACCOUNTS]["response"]["value"];
            assert_eq!(accounts["servers"][0]["kind"], "local_stdio", "{accounts}");

            let result: Value =
                serde_json::from_str(outcome["result"]["result_json"].as_str().unwrap()).unwrap();
            let seen: Value =
                serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
            for (what, code) in seen["refused"].as_object().unwrap() {
                let code = code.as_i64().unwrap() as i32;
                assert!(
                    [libc::EACCES, libc::EPERM].contains(&code),
                    "{what}: {code}"
                );
            }
            for (what, code) in seen["allowed"].as_object().unwrap() {
                assert_eq!(code, 0, "{what}");
            }
            let mut names: Vec<_> = seen["variables"].as_array().unwrap().clone();
            names.sort_by_key(|n| n.to_string());
            assert_eq!(
                names,
                ["COGLET_MCP_STDIO_FIXTURE", "CONFIG", "DATA", "PATH", "PINS"]
            );
            // No process of this user can look into the adapter either.
            // SAFETY: geteuid has no preconditions.
            if unsafe { libc::geteuid() } != 0 {
                assert!(std::fs::File::open(format!("/proc/{adapter}/environ")).is_err());
            }
        });
    }

    pub fn the_kill_file_stops_launches_and_reaps_the_server() {
        let env = Env::new();
        std::fs::write(env.path("stop/kill"), "").unwrap();
        env.run(&[], |_, _| {
            std::thread::sleep(Duration::from_millis(500));
            assert!(env.server().is_none(), "launched despite the kill file");
        });
        std::fs::remove_file(env.path("stop/kill")).unwrap();
        std::fs::remove_dir_all(env.path("surface")).unwrap();
        std::fs::remove_file(env.path("state.wal")).unwrap();
        env.run(&[], |_, _| {
            wait("launch", || env.server().is_some());
            let server = env.server().unwrap();
            assert!(server.exists());
            std::fs::write(env.path("stop/kill"), "").unwrap();
            wait("the server to be reaped", || !server.exists());
        });
    }
}

fn main() {
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    {
        if std::env::var_os("COGLET_MCP_STDIO_FIXTURE").is_some() {
            return linux::serve();
        }
        let tests: [(&str, fn()); 2] = [
            (
                "a_pinned_call_runs_in_a_sandbox",
                linux::a_pinned_call_runs_in_a_sandbox,
            ),
            (
                "the_kill_file_stops_launches_and_reaps_the_server",
                linux::the_kill_file_stops_launches_and_reaps_the_server,
            ),
        ];
        // As much of the libtest command line as cargo and nextest use.
        let args: Vec<String> = std::env::args().skip(1).collect();
        let has = |flag: &str| args.iter().any(|a| a == flag);
        let (mut filters, mut skips) = (Vec::new(), Vec::new());
        let mut rest = args.iter();
        while let Some(arg) = rest.next() {
            match arg.as_str() {
                "--skip" => skips.extend(rest.next()),
                "--format" | "--test-threads" => drop(rest.next()),
                a if !a.starts_with('-') => filters.push(a),
                _ => {}
            }
        }
        for (name, test) in tests {
            let matches = |f: &str| {
                if has("--exact") {
                    name == f
                } else {
                    name.contains(f)
                }
            };
            if has("--ignored")
                || skips.iter().any(|s| matches(s))
                || !(filters.is_empty() || filters.iter().any(|f| matches(f)))
            {
                continue;
            }
            if has("--list") {
                println!("{name}: test");
            } else {
                test();
                println!("test {name} ... ok");
            }
        }
    }
}
