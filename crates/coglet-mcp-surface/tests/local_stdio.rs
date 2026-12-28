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
    use std::io::{BufRead, Error, Write};
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    const C: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const S: &str = "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const ACCOUNTS: &str = "8888888888888888888888888888888a";
    const FIXTURE: &str = "COGLET_MCP_STDIO_FIXTURE";

    /// The `errno` of a system call that just returned `result`.
    fn sys(result: impl Into<i64>) -> i32 {
        if result.into() < 0 {
            Error::last_os_error().raw_os_error().unwrap()
        } else {
            0
        }
    }

    fn io<T>(result: std::io::Result<T>) -> i32 {
        result.err().map_or(0, |e| e.raw_os_error().unwrap())
    }

    /// What the sandboxed server can do: the `errno` of each attempt.
    #[rustfmt::skip]
    fn probe() -> Value {
        let dir = PathBuf::from(std::env::var("DIR").unwrap());
        let pins = dir.join("pins/s.json");
        let name = std::ffi::CString::new(pins.to_str().unwrap()).unwrap();
        // SAFETY: system calls on plain integers, live buffers and a C string.
        unsafe {
            let parent = libc::getppid();
            let me = libc::getpid();
            let mut limit: libc::rlimit = std::mem::zeroed();
            let mut pair = [0; 2];
            let mut limit_of = |pid| {
                sys(libc::prlimit(pid, libc::RLIMIT_NOFILE, std::ptr::null(), &mut limit))
            };
            let mut pair_of = |kind| {
                sys(libc::socketpair(libc::AF_UNIX, kind, 0, pair.as_mut_ptr()))
            };
            json!({
                "refused": {
                    "read_config": io(std::fs::File::open(dir.join("cfg/mcp.json"))),
                    "read_pins": io(std::fs::File::open(&pins)),
                    "truncate_pins": sys(libc::truncate(name.as_ptr(), 0)),
                    "chmod_pins": sys(libc::chmod(name.as_ptr(), 0o666)),
                    "create_beside_pins": io(std::fs::File::create(pins.with_extension("new"))),
                    "read_parent": io(std::fs::File::open(format!("/proc/{parent}/environ"))),
                    "kill_parent": sys(libc::kill(parent, 0)),
                    "ptrace_parent": sys(libc::ptrace(libc::PTRACE_ATTACH, parent, 0, 0)),
                    "limit_parent": limit_of(parent),
                    "own_session": sys(libc::setsid()),
                    "own_group": sys(libc::setpgid(0, 0)),
                    "unix_socket": sys(libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0)),
                    "datagram_pair": pair_of(libc::SOCK_DGRAM),
                    "own_signals": sys(libc::fcntl(1, libc::F_SETOWN, parent)),
                },
                "allowed": {
                    "signal_self": sys(libc::syscall(libc::SYS_tgkill, me, me, 0)),
                    "own_limit": limit_of(0),
                    "stream_pair": pair_of(libc::SOCK_STREAM),
                    "write_data": io(std::fs::write(dir.join("data/out"), "x")),
                },
                "variables": std::env::vars().map(|(name, _)| name).collect::<Vec<_>>(),
            })
        }
    }

    /// The MCP server the adapter launches. It records its pid at launch.
    fn serve() {
        let dir = PathBuf::from(std::env::var("DIR").unwrap());
        std::fs::write(dir.join("data/pid"), std::process::id().to_string()).unwrap();
        let ping = dir.join("data/ping").exists();
        let mut lines = std::io::stdin().lock().lines();
        while let Some(line) = lines.next() {
            let message: Value = serde_json::from_str(&line.unwrap()).unwrap();
            let tool = |name| json!({"name": name, "inputSchema": {"type": "object"}});
            let method = message["method"].as_str();
            let result = match method {
                None => {
                    record(&dir, &message);
                    continue;
                }
                Some("initialize") => json!({}),
                Some("tools/list") => {
                    json!({"tools": [tool("probe"), tool("peek"), tool("drift")]})
                }
                Some("tools/call") => {
                    if ping {
                        // The call is answered only after the ping is.
                        send(&json!({"jsonrpc": "2.0", "id": "r", "method": "roots/list"}));
                        send(&json!({"jsonrpc": "2.0", "id": 7, "method": "ping"}));
                        for line in lines.by_ref() {
                            let answer: Value = serde_json::from_str(&line.unwrap()).unwrap();
                            record(&dir, &answer);
                            if answer["id"] == 7 {
                                break;
                            }
                        }
                    }
                    json!({"content": [{"type": "text", "text": probe().to_string()}]})
                }
                _ => continue,
            };
            send(&json!({"jsonrpc": "2.0", "id": message["id"], "result": result}));
            // By now nothing is asked of the server.
            if ping && method == Some("tools/list") {
                send(&json!({"jsonrpc": "2.0", "id": "idle", "method": "ping"}));
            }
        }
    }

    fn send(message: &Value) {
        println!("{message}");
        std::io::stdout().flush().unwrap();
    }

    /// Keep an answer the server received, for the test to read.
    fn record(dir: &Path, answer: &Value) {
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(dir.join("data/answers"))
            .unwrap();
        writeln!(file, "{answer}").unwrap();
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
        let cases = cases.as_array().unwrap();
        let case = cases.iter().find(|c| c["name"] == "no-effects").unwrap();
        let mut s = case["steps"][0]["send"].clone();
        s["manifest"]["id"] = json!(C);
        s["contract_profile"] = json!("surface-0.2");
        s["initial_actions"] = json!(actions);
        s["initial_effect_ids"]["actions"] = actions.iter().map(|a| a["id"].clone()).collect();
        s["supervisor_reads"] = json!([{"surface": S, "coglet": C, "operation": "mcp.accounts",
            "args": {}, "correlation_id": ACCOUNTS, "timeout_us": 5_000_000}]);
        s
    }

    /// Where this executable's libraries are, for a host that keeps them outside
    /// the system directories the sandbox already grants.
    fn libraries() -> std::collections::BTreeSet<PathBuf> {
        let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
        maps.lines()
            .filter_map(|line| Path::new(&line[line.find('/')?..]).parent())
            .filter(|dir| dir.to_str().is_some_and(|d| d.contains("/lib")))
            .filter(|dir| !dir.starts_with("/lib") && !dir.starts_with("/usr/lib"))
            .filter(|dir| !dir.starts_with(std::env::temp_dir()))
            .map(Path::to_path_buf)
            .collect()
    }

    /// A directory with a config for this executable as a local server.
    struct Env(tempfile::TempDir);

    impl Env {
        fn new() -> Self {
            let env = Self(tempfile::tempdir().unwrap());
            for name in ["cfg", "pins", "data", "stop"] {
                std::fs::create_dir(env.path(name)).unwrap();
            }
            let server = env.path("server");
            std::fs::copy(std::env::current_exe().unwrap(), &server).unwrap();
            let script = env.path("script");
            std::fs::write(&script, format!("#!{}\n", server.display())).unwrap();
            for program in [&server, &script] {
                std::fs::set_permissions(program, PermissionsExt::from_mode(0o755)).unwrap();
            }
            let mut read = libraries();
            read.insert(server);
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
                    "transport": {"kind": "local_stdio", "command": script,
                        "allow_read": read, "allow_write": [env.path("data")],
                        "env": {FIXTURE: "1", "DIR": env.0.path()}}}]}),
            );
            env
        }

        fn path(&self, name: &str) -> PathBuf {
            self.0.path().join(name)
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
            let _ = std::fs::remove_dir_all(self.path("surface"));
            let _ = std::fs::remove_file(self.path("state.wal"));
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
            let mut command = Command::new(env!("CARGO_BIN_EXE_coglet-mcp-surface"));
            command.args(["--runtime-uid", &uid.to_string()]);
            command.args(["--surface", S, "--coglet", C]);
            for (flag, name) in [
                ("--config", "cfg/mcp.json"),
                ("--socket", "sock/control"),
                ("--state", "surface"),
                ("--kill-file", "stop/kill"),
            ] {
                command.arg(flag).arg(self.path(name));
            }
            let adapter = Adapter(command.spawn().unwrap());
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

    fn a_pinned_call_runs_in_a_sandbox() {
        let call = |n, tool| {
            json!({"coglet": C, "id": id(n), "capability": "mcp.call",
                "args": {"server": "s", "tool": tool, "args_json": "{}"},
                "deadline": 50_000_000, "correlation_id": id(n + 100)})
        };
        let actions = [call(1, "probe"), call(2, "peek"), call(3, "drift")];
        Env::new().run(&actions, |state, adapter| {
            wait("the calls", || {
                let s = state();
                (1..=3).all(|n| {
                    let d = &s["dispatches"][id(n)];
                    d["outcome"].is_object() || d["accept"]["accepted"] == false
                })
            });
            let state = state();
            let outcome = &state["dispatches"][id(1)]["outcome"];
            assert_eq!(outcome["status"], "succeeded", "{outcome:#}");
            for n in [2, 3] {
                let d = &state["dispatches"][id(n)];
                let ran = d["outcome"].is_object();
                let error = &d[if ran { "outcome" } else { "accept" }]["error"];
                assert_eq!(error["code"], "permission_denied", "{n}: {d:#}");
            }
            let accounts = &state["supervisor_reads"][ACCOUNTS]["response"]["value"];
            assert_eq!(accounts["servers"][0]["kind"], "local_stdio", "{accounts}");

            let parse = |v: &Value| serde_json::from_str::<Value>(v.as_str().unwrap()).unwrap();
            let result = parse(&outcome["result"]["result_json"]);
            let seen = parse(&result["content"][0]["text"]);
            for (what, code) in seen["refused"].as_object().unwrap() {
                let denied = [libc::EACCES, libc::EPERM].map(i64::from);
                assert!(denied.contains(&code.as_i64().unwrap()), "{what}: {code}");
            }
            for (what, code) in seen["allowed"].as_object().unwrap() {
                assert_eq!(code, 0, "{what}");
            }
            let names = seen["variables"].as_array().unwrap();
            let mut names: Vec<_> = names.iter().filter_map(Value::as_str).collect();
            names.sort_unstable();
            assert_eq!(names, [FIXTURE, "DIR", "PATH"]);
            // No process of this user can look into the adapter either.
            // SAFETY: geteuid has no preconditions.
            if unsafe { libc::geteuid() } != 0 {
                assert!(std::fs::File::open(format!("/proc/{adapter}/environ")).is_err());
            }
        });
    }

    fn the_kill_file_stops_launches_and_reaps_the_server() {
        let env = Env::new();
        std::fs::write(env.path("stop/kill"), "").unwrap();
        env.run(&[], |_, _| {
            std::thread::sleep(Duration::from_millis(500));
            assert!(env.server().is_none(), "launched despite the kill file");
        });
        std::fs::remove_file(env.path("stop/kill")).unwrap();
        env.run(&[], |_, _| {
            wait("launch", || env.server().is_some());
            let server = env.server().unwrap();
            assert!(server.exists());
            std::fs::write(env.path("stop/kill"), "").unwrap();
            wait("the server to be reaped", || !server.exists());
        });
    }

    fn a_ping_is_answered_during_a_call_and_while_idle() {
        let env = Env::new();
        std::fs::write(env.path("data/ping"), "").unwrap();
        let answers = || -> Vec<Value> {
            let text = std::fs::read_to_string(env.path("data/answers")).unwrap_or_default();
            // A line still being written is left for the next look.
            text.split_inclusive('\n')
                .filter(|line| line.ends_with('\n'))
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        };
        let pong = |id: Value| json!({"jsonrpc": "2.0", "id": id, "result": {}});
        // With no action, only the idle worker reads the server.
        env.run(&[], |_, _| {
            wait("the answer while idle", || !answers().is_empty());
            assert_eq!(answers(), [pong(json!("idle"))]);
        });

        std::fs::remove_file(env.path("data/answers")).unwrap();
        let call = json!({"coglet": C, "id": id(1), "capability": "mcp.call",
            "args": {"server": "s", "tool": "probe", "args_json": "{}"},
            "deadline": 50_000_000, "correlation_id": id(101)});
        env.run(&[call], |state, _| {
            wait("the call", || {
                state()["dispatches"][id(1)]["outcome"].is_object()
            });
            let outcome = &state()["dispatches"][id(1)]["outcome"];
            assert_eq!(outcome["status"], "succeeded", "{outcome:#}");
            // Neither look answered the other request.
            let seen = answers();
            assert!(seen.contains(&pong(json!(7))), "{seen:?}");
            assert!(seen.iter().all(|answer| answer["id"] != "r"), "{seen:?}");
        });
    }

    /// The server if launched as one; else the tests, taking as much of the
    /// libtest command line as cargo and nextest use.
    #[rustfmt::skip]
    pub fn main() {
        if std::env::var_os(FIXTURE).is_some() {
            return serve();
        }
        let tests: [(&str, fn()); 3] = [
            ("a_ping_is_answered_during_a_call_and_while_idle", a_ping_is_answered_during_a_call_and_while_idle),
            ("a_pinned_call_runs_in_a_sandbox", a_pinned_call_runs_in_a_sandbox),
            ("the_kill_file_stops_launches_and_reaps_the_server", the_kill_file_stops_launches_and_reaps_the_server),
        ];
        let (mut filters, mut skips, mut list, mut exact) = (Vec::new(), Vec::new(), false, false);
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--list" => list = true,
                "--exact" => exact = true,
                // None is ignored.
                "--ignored" => return,
                "--skip" => skips.extend(args.next()),
                "--format" | "--test-threads" => drop(args.next()),
                _ if !arg.starts_with('-') => filters.push(arg),
                _ => {}
            }
        }
        for (name, test) in tests {
            let matches = |f: &String| if exact { name == f } else { name.contains(f.as_str()) };
            if skips.iter().any(matches) || !(filters.is_empty() || filters.iter().any(matches)) {
                continue;
            }
            if list {
                println!("{name}: test");
            } else {
                test();
                println!("test {name} ... ok");
            }
        }
    }
}

fn main() {
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    linux::main();
}
