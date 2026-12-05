#![cfg(all(unix, feature = "native-engine"))]

use serde_json::{Value, json};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{fs::OpenOptionsExt, net::UnixStream, process::CommandExt},
    },
    path::Path,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

const OWNER: &str = "coglet:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const FACE: &str = "surface:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const APP: &str = "surface:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const MCP: &str = "surface:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";

struct Runtime(Child);
impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn private_file(path: &Path, value: &Value) {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(&serde_json::to_vec(value).unwrap()).unwrap();
}

fn duplicate(fd: i32) -> File {
    let fd = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 10) };
    assert!(fd >= 10);
    unsafe { File::from_raw_fd(fd) }
}

fn hello(path: &Path, surface: &str) -> UnixStream {
    let until = Instant::now() + Duration::from_secs(8);
    let mut stream = loop {
        if let Ok(s) = UnixStream::connect(path) {
            break s;
        }
        assert!(
            Instant::now() < until,
            "runtime did not bind {}",
            path.display()
        );
        thread::sleep(Duration::from_millis(10));
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let raw = coglet_runtime::cbor(&json!({"type":"hello","body":{
        "surface":surface,"offer":{"versions":["0.1","0.2"]},"clock":1000,
        "correlation_id":"1".repeat(32)
    }}))
    .unwrap();
    stream.write_all(&(raw.len() as u32).to_be_bytes()).unwrap();
    stream.write_all(&raw).unwrap();
    let mut size = [0; 4];
    stream.read_exact(&mut size).unwrap();
    let size = u32::from_be_bytes(size) as usize;
    assert!(size > 0 && size <= coglet_runtime::SURFACE_MAX_FRAME);
    let mut raw = vec![0; size];
    stream.read_exact(&mut raw).unwrap();
    let message: Value = coglet_types::decode_profile(&raw)
        .unwrap()
        .deserialized()
        .unwrap();
    assert_eq!(message["type"], "hello_reply");
    assert_eq!(message["body"]["selection"]["version"], "0.2");
    stream
}

fn send_surface(stream: &mut UnixStream, value: &Value) {
    let raw = coglet_runtime::cbor(value).unwrap();
    stream.write_all(&(raw.len() as u32).to_be_bytes()).unwrap();
    stream.write_all(&raw).unwrap();
}

fn receive_surface(stream: &mut UnixStream) -> Value {
    let mut size = [0; 4];
    stream.read_exact(&mut size).unwrap();
    let size = u32::from_be_bytes(size) as usize;
    assert!((1..=coglet_runtime::SURFACE_MAX_FRAME).contains(&size));
    let mut raw = vec![0; size];
    stream.read_exact(&mut raw).unwrap();
    coglet_types::decode_profile(&raw)
        .unwrap()
        .deserialized()
        .unwrap()
}

fn persist_epoch(path: &Path, surface: &str, epoch: u64) {
    let mut stream = hello(path, surface);
    for value in [
        json!({"type":"capabilities","body":{"revision":1,"clock":1000,"entries":[],"correlation_id":"2".repeat(32)}}),
        json!({"type":"grants","body":{"epoch":epoch,"entries":[],"correlation_id":"3".repeat(32)}}),
    ] {
        let bytes = coglet_runtime::cbor(&value).unwrap();
        stream
            .write_all(&(bytes.len() as u32).to_be_bytes())
            .unwrap();
        stream.write_all(&bytes).unwrap();
    }
    stream.shutdown(std::net::Shutdown::Write).unwrap();
    let mut replies = Vec::new();
    stream.read_to_end(&mut replies).unwrap();
    assert!(replies.is_empty(), "surface rejected the epoch frames");
}

fn write_control(stream: &mut UnixStream, command: u8, value: Option<Value>) {
    let mut bytes = vec![command];
    if let Some(value) = value {
        bytes.extend(serde_json::to_vec(&value).unwrap());
    }
    stream
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .unwrap();
    stream.write_all(&bytes).unwrap();
}

fn expect(stream: &mut UnixStream, expected: u8) {
    let mut code = [0];
    stream.read_exact(&mut code).unwrap();
    assert_eq!(code, [expected]);
}

fn command(stream: &mut UnixStream, command: u8, value: Option<Value>, expected: u8) {
    write_control(stream, command, value);
    expect(stream, expected);
}

struct Installation {
    directory: tempfile::TempDir,
    setup: Value,
    catalog: std::path::PathBuf,
    pin: String,
}

impl Installation {
    fn new() -> Self {
        let directory = tempfile::Builder::new()
            .prefix("mcp-boot-")
            .tempdir()
            .unwrap();
        let root = directory.path();
        // tempfile directories follow the process umask. The native MCP
        // listener requires an owner-only installation parent in every domain.
        std::fs::set_permissions(
            root,
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let binding = |surface| json!({"surface":surface,"permitted_coglets":[OWNER]});
        private_file(&root.join("binding.json"), &binding(FACE));
        private_file(&root.join("router_binding.json"), &binding(APP));
        private_file(&root.join("mcp-binding.json"), &binding(MCP));
        let cases: Value =
            serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
        let mut setup = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == "no-effects")
            .unwrap()["steps"][0]["send"]
            .clone();
        setup["manifest"]["id"] = json!(OWNER);
        setup["contract_profile"] = json!("surface-0.2");
        private_file(&root.join("setup.json"), &setup);

        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/softmax-mac/Resources/Catalogs");
        let catalog = source.join("mcp.catalog.v1.json");
        let pin = std::fs::read_to_string(source.join("mcp.catalog.v1.sha256"))
            .unwrap()
            .trim()
            .to_owned();
        Self {
            directory,
            setup,
            catalog,
            pin,
        }
    }

    fn root(&self) -> &Path {
        self.directory.path()
    }

    fn start(&self, runtime: &Path) -> (Runtime, UnixStream) {
        let root = self.root();
        let face = root.join("run/f");
        let app = root.join("run/a");
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(root.join("host.lock"))
            .unwrap();
        assert_eq!(
            unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        let (parent, child) = UnixStream::pair().unwrap();
        parent
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let lock_copy = duplicate(lock.as_raw_fd());
        let child_copy = duplicate(child.as_raw_fd());
        let uid = unsafe { libc::getuid() }.to_string();
        let mut process = Command::new(runtime);
        process
            .current_dir(root)
            .arg("--surface-service-socket")
            .arg(&face)
            .arg(root.join("binding.json"))
            .arg(&uid)
            .arg(root.join("state.wal"))
            .arg(root.join("setup.json"))
            .args(["--contract-profile", "surface-0.2"])
            .arg("--additional-surface-binding")
            .arg(&app)
            .arg(root.join("router_binding.json"))
            .arg(&uid)
            .arg("--trusted-extension-catalog")
            .arg(&self.catalog)
            .arg(&self.pin);
        let inherited_lock = lock_copy.as_raw_fd();
        let inherited_control = child_copy.as_raw_fd();
        unsafe {
            process.pre_exec(move || {
                if libc::dup2(inherited_lock, 3) != 3 || libc::dup2(inherited_control, 4) != 4 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let process = Runtime(process.spawn().unwrap());
        drop((lock, lock_copy, child, child_copy));
        hello(&face, FACE);
        hello(&app, APP);
        (process, parent)
    }
}

fn wait(process: &mut Runtime) {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = process.0.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(Instant::now() < until, "child remained after custody ended");
        thread::sleep(Duration::from_millis(10));
    }
}

fn uptime_ns() -> u64 {
    #[cfg(target_os = "macos")]
    let clock = libc::CLOCK_UPTIME_RAW;
    #[cfg(not(target_os = "macos"))]
    let clock = libc::CLOCK_MONOTONIC;
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    assert_eq!(unsafe { libc::clock_gettime(clock, &mut time) }, 0);
    time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64
}

#[test]
fn app_bootstrap_serves_both_bindings_and_refuses_unsigned_control_without_releasing_fd3() {
    let install = Installation::new();
    let root = install.root();
    let (mut process, mut parent) = install.start(Path::new(env!("CARGO_BIN_EXE_softmax-runtime")));
    let independent = File::open(root.join("host.lock")).unwrap();
    assert_eq!(
        unsafe { libc::flock(independent.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        -1
    );

    let helper_path = root.join("run/mcp.sock");
    let helper = std::os::unix::net::UnixListener::bind(&helper_path).unwrap();
    std::fs::set_permissions(
        &helper_path,
        std::os::unix::fs::PermissionsExt::from_mode(0o600),
    )
    .unwrap();
    helper.set_nonblocking(true).unwrap();
    command(
        &mut parent,
        b'A',
        Some(json!({
            "surface":MCP,"owner":OWNER,"operations":["mcp.accounts"],"catalog_pin":install.pin,
            "deadline_ns":uptime_ns() + 5_000_000_000,"socket":helper_path,"token":vec![1u8; 32]
        })),
        b'X',
    );
    assert_eq!(
        helper.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    command(&mut parent, b'D', None, b'D');
    persist_epoch(&root.join("run/f"), FACE, 7);
    persist_epoch(&root.join("run/a"), APP, 11);
    drop(parent);
    wait(&mut process);
    assert_eq!(
        unsafe { libc::flock(independent.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    let wal = coglet_runtime::DurableStore::open(&root.join("state.wal")).unwrap();
    let state = wal.state().unwrap();
    assert!(
        state["surface_epochs"][FACE]
            .as_u64()
            .is_some_and(|epoch| epoch >= 7)
    );
    assert!(
        state["surface_epochs"][APP]
            .as_u64()
            .is_some_and(|epoch| epoch >= 11)
    );
    assert!(state["surface_epochs"][MCP].is_null());
    drop(wal);
    let catalog = coglet_runtime::TrustedExtensionCatalog::from_pinned_bytes_with_profile(
        &std::fs::read(&install.catalog).unwrap(),
        &install.pin,
        coglet_runtime::ContractProfile::Surface02,
    )
    .unwrap();
    coglet_runtime::RuntimeService::open_with_catalog(
        &root.join("state.wal"),
        &install.setup,
        128,
        catalog,
    )
    .unwrap();
}

#[test]
fn ordinary_app_listeners_refuse_mcp_capabilities_and_grants_and_dispatch_speech() {
    let mut install = Installation::new();
    let blocked = "7".repeat(32);
    let speech = "8".repeat(32);
    install.setup["initial_actions"] = json!([
        {"coglet":OWNER,"id":blocked,"capability":"mcp.call","deadline":50_000_000,
         "correlation_id":blocked,"args":{"server":"absent","tool":"absent","args_json":"{}"}},
        {"coglet":OWNER,"id":speech,"capability":"speech.speak_chunk","deadline":50_000_000,
         "correlation_id":speech,"args":{"stream":"1".repeat(32),"chunk":0,"text":"hello","final":true}}
    ]);
    install.setup["initial_effect_ids"]["actions"] = json!([blocked, speech]);
    std::fs::write(
        install.root().join("setup.json"),
        serde_json::to_vec(&install.setup).unwrap(),
    )
    .unwrap();
    let (mut process, control) = install.start(Path::new(env!("CARGO_BIN_EXE_softmax-runtime")));
    let speech_caps = json!({"type":"capabilities","body":{"revision":1,"clock":1000,
        "entries":[{"name":"speech.control","events":[],"reads":[],"actions":["speech.speak_chunk"],
          "exclusive":["audio.speaker"],"schemas":{"speech.speak_chunk":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speak-chunk"}}],
        "correlation_id":"2".repeat(32)}});
    let mcp_caps = json!({"type":"capabilities","body":{"revision":1,"clock":1000,
        "entries":[{"name":"mcp.bridge","events":[],"reads":["mcp.accounts"],"actions":[],
          "exclusive":[],"schemas":{"mcp.accounts":"https://softmax.com/schemas/mcp/v1#mcp-accounts-result"}}],
        "correlation_id":"2".repeat(32)}});
    let grant = |operations: &[&str]| {
        json!({"type":"grants","body":{"epoch":1,
        "entries":[{"coglet":OWNER,"operations":operations,"resources":["audio.speaker"],"expires":10_000_000}],
        "correlation_id":"3".repeat(32)}})
    };
    for (path, identity) in [("run/f", FACE), ("run/a", APP)] {
        let path = install.root().join(path);
        let mut peer = hello(&path, identity);
        send_surface(&mut peer, &mcp_caps);
        // A terminal capability refusal closes immediately, without a grant
        // or a half-close from the peer.
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
        let mut peer = hello(&path, identity);
        send_surface(&mut peer, &speech_caps);
        // Neither ordinary listener can advertise MCP, so the unknown-operation
        // check also rejects this mixed snapshot. The signed overgrant case
        // exercises the grant fence with an advertised operation.
        send_surface(&mut peer, &grant(&["speech.speak_chunk", "mcp.accounts"]));
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    }

    // Refusal must leave epoch 1 available on both bindings.
    persist_epoch(&install.root().join("run/a"), APP, 1);
    let mut peer = hello(&install.root().join("run/f"), FACE);
    send_surface(&mut peer, &speech_caps);
    send_surface(&mut peer, &grant(&["speech.speak_chunk"]));
    // The earlier MCP action is for a different attachment. It must neither
    // be dispatched nor head-of-line block valid speech on this listener.
    let action = receive_surface(&mut peer);
    assert_eq!(action["type"], "act");
    assert_eq!(action["body"]["action"]["id"], speech);
    drop((peer, control));
    wait(&mut process);
    let wal = coglet_runtime::DurableStore::open(&install.root().join("state.wal")).unwrap();
    assert!(wal.state().unwrap()["dispatches"][blocked].is_null());
    assert_eq!(wal.state().unwrap()["surface_epochs"][APP], 1);
    assert_eq!(wal.state().unwrap()["surface_epochs"][FACE], 1);
}

mod signed {
    use super::*;
    use std::path::PathBuf;
    use std::{
        fs,
        os::unix::fs::{DirBuilderExt, MetadataExt},
        process::Stdio,
    };

    const ACTION: &str = "44444444444444444444444444444444";
    const READ: &str = "33333333333333333333333333333333";
    const SETTINGS_OPS: &[&str] = &["mcp.accounts", "mcp.catalog"];
    const BROAD_OPS: &[&str] = &[
        "mcp.accounts",
        "mcp.call",
        "mcp.catalog",
        "mcp.catalog_changed",
    ];

    fn sign(path: &Path, identity: &str, identifier: &str) {
        assert!(
            Command::new("/usr/bin/codesign")
                .args([
                    "--force",
                    "--sign",
                    identity,
                    "--identifier",
                    identifier,
                    "--options",
                    "runtime",
                    "--timestamp=none"
                ])
                .arg(path)
                .status()
                .unwrap()
                .success()
        );
    }

    fn team(path: &Path) -> String {
        let output = Command::new("/usr/bin/codesign")
            .args(["-d", "--verbose=4"])
            .arg(path)
            .output()
            .unwrap();
        assert!(output.status.success());
        let details = String::from_utf8(output.stderr).unwrap();
        let team = details
            .lines()
            .find_map(|line| line.strip_prefix("TeamIdentifier="))
            .unwrap();
        assert_eq!(team.len(), 10, "a real Apple Team identity is required");
        team.to_owned()
    }

    fn private_dir(path: &Path) {
        fs::DirBuilder::new().mode(0o700).create(path).unwrap();
    }

    fn make_history(install: &Installation) -> Value {
        let path = install.root().join("mcp-surface");
        private_dir(&path);
        let ledger = path.join("ledger.cbor");
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&ledger)
            .unwrap();
        file.write_all(
            &coglet_runtime::cbor(&json!({
                "identity":MCP,"contract_profile":"surface-0.2","catalog_pin":install.pin,
                "epoch":0,"work_epoch":0,"sequence":0,"killed":false,"running":false,"records":{}
            }))
            .unwrap(),
        )
        .unwrap();
        let history = fs::metadata(ledger).unwrap();
        let directory = fs::metadata(path).unwrap();
        json!({
            "directoryDevice": directory.dev(), "directoryInode": directory.ino(),
            "history": {
                "device":history.dev(),"inode":history.ino(),"size":history.size(),
                "modifiedSeconds":history.mtime(),"modifiedNanos":history.mtime_nsec(),
                "changedSeconds":history.ctime(),"changedNanos":history.ctime_nsec()
            }
        })
    }

    fn helper(
        install: &Installation,
        executable: &Path,
        team: &str,
        deadline: u64,
        operations: &[&str],
    ) -> (Runtime, UnixStream, PathBuf, [u8; 32]) {
        let (mut parent, child) = UnixStream::pair().unwrap();
        parent
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        parent
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let copy = duplicate(child.as_raw_fd());
        let fd = copy.as_raw_fd();
        let mut cli = Command::new(executable);
        cli.arg("--app-control").stdout(Stdio::null());
        unsafe {
            cli.pre_exec(move || {
                if libc::dup2(fd, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let history = make_history(install);
        let process = Runtime(cli.spawn().unwrap());
        drop((child, copy));
        let directory = install.root().join("m");
        let config = serde_json::to_vec(&json!({
            "identity":MCP,"owner":OWNER,"runtimeUID":unsafe { libc::getuid() },
            "teamID":team,"runtimeSigningIdentifier":"cogletd","runDirectory":directory,
            "ledgerDirectory":install.root().join("mcp-surface"),"installedLedger":history,
            "newIdentity":false,"pins":[],"localServers":[],"managedServers":[],
            "approvalDeadlineNS":deadline,"grants":{"operations":operations,"expires":300_000_000}
        }))
        .unwrap();
        parent
            .write_all(&(config.len() as u32).to_be_bytes())
            .unwrap();
        parent.write_all(&config).unwrap();
        let mut readiness = [0; 96];
        parent
            .read_exact(&mut readiness)
            .expect("signed production helper readiness");
        assert_eq!(&readiness[32..], install.pin.as_bytes());
        assert!(
            !directory.join("mcp.token").exists(),
            "app launch used a bearer file"
        );
        (
            process,
            parent,
            directory.join("mcp.sock"),
            readiness[..32].try_into().unwrap(),
        )
    }

    fn state(install: &Installation) -> Value {
        let wal = install.root().join("state.wal");
        let copy = install.root().join("snapshot.wal");
        fs::copy(wal, &copy).unwrap();
        coglet_runtime::DurableStore::open(&copy)
            .unwrap()
            .state()
            .unwrap()
            .clone()
    }

    fn signed_session(runtime: &Path, mcp: &Path, mode: &str) {
        let mut install = Installation::new();
        let action = json!({
            "coglet":OWNER,"id":ACTION,"capability":"mcp.call",
            "args":{"server":"absent","tool":"absent","args_json":"{}"},
            "deadline":60_000_000,"correlation_id":ACTION
        });
        install.setup["initial_actions"] = json!([action]);
        install.setup["initial_effect_ids"]["actions"] = json!([ACTION]);
        install.setup["supervisor_reads"] = json!([{
            "surface":MCP,"coglet":OWNER,"operation":"mcp.accounts","args":{},
            "correlation_id":READ,"timeout_us":1_000_000
        }]);
        fs::write(
            install.root().join("setup.json"),
            serde_json::to_vec(&install.setup).unwrap(),
        )
        .unwrap();
        let (mut runtime_process, mut control) = install.start(runtime);
        if mode == "wrong-app-id" {
            let path = install.root().join("run/mcp.sock");
            let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
            fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600))
                .unwrap();
            listener.set_nonblocking(true).unwrap();
            command(
                &mut control,
                b'A',
                Some(json!({
                    "surface":MCP,"owner":OWNER,"operations":BROAD_OPS,"catalog_pin":install.pin,
                    "deadline_ns":uptime_ns() + 5_000_000_000,"socket":path,"token":vec![0;32]
                })),
                b'X',
            );
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            drop(control);
            wait(&mut runtime_process);
            return;
        }

        // A short finite approval is shared by both production children. Start
        // the clock after booting the runtime to avoid including unrelated IO.
        let deadline = uptime_ns()
            + if mode == "expiry" {
                4_000_000_000
            } else {
                15_000_000_000
            };
        let metadata_only = mode == "settings-metadata";
        let overgrant = mode == "helper-overgrant";
        let reviewed_operations = if metadata_only || overgrant {
            SETTINGS_OPS
        } else {
            BROAD_OPS
        };
        let helper_operations = if overgrant {
            BROAD_OPS
        } else {
            reviewed_operations
        };
        let (mut helper, lifeline, path, token) =
            helper(&install, mcp, &team(runtime), deadline, helper_operations);
        let pin = if mode == "wrong-pin" {
            "0".repeat(64)
        } else {
            install.pin.clone()
        };
        let mut token = token;
        if mode == "wrong-bearer" {
            token[0] ^= 1;
        }
        let request = json!({"surface":MCP,"owner":OWNER,"operations":reviewed_operations,"catalog_pin":pin,
            "deadline_ns":deadline,"socket":path,"token":token});
        let admitted = !overgrant && !matches!(mode, "wrong-pin" | "wrong-bearer");
        command(
            &mut control,
            b'A',
            Some(request),
            if admitted { b'A' } else { b'X' },
        );
        if admitted {
            let until = Instant::now() + Duration::from_secs(2);
            loop {
                let snapshot = state(&install);
                if snapshot["supervisor_reads"][READ]["response"]["ok"] == true
                    && (metadata_only
                        || snapshot["dispatches"][ACTION]["accept"]["accepted"] == false)
                {
                    break;
                }
                assert!(Instant::now() < until, "missing durable effects for {mode}");
                thread::sleep(Duration::from_millis(10));
            }
        }
        match mode {
            "disable" | "settings-metadata" => command(&mut control, b'D', None, b'D'),
            "expiry" => expect(&mut control, b'X'),
            "helper-fault" => {
                helper.0.kill().unwrap();
                expect(&mut control, b'X');
                assert!(!helper.0.wait().unwrap().success());
            }
            _ => (),
        }
        if mode == "parent-loss" {
            drop(control);
            wait(&mut runtime_process);
            // The app-side helper lifeline is still open. The attached runtime
            // had to cancel the helper-facing socket before exiting.
            wait(&mut helper);
        } else {
            if overgrant || (admitted && mode != "helper-fault") {
                // No reconnect, even with the app lifeline open.
                wait(&mut helper);
            } else if !admitted {
                assert!(
                    helper.0.try_wait().unwrap().is_none(),
                    "refused helper lost custody"
                );
            }
            drop(lifeline);
            if mode != "helper-fault" {
                wait(&mut helper);
            }
            hello(&install.root().join("run/f"), FACE);
            hello(&install.root().join("run/a"), APP);
            drop(control);
            wait(&mut runtime_process);
        }
        let final_state = state(&install);
        if metadata_only {
            let reply = &final_state["supervisor_reads"][READ]["response"];
            assert_eq!(reply["ok"], true);
            assert_eq!(reply["value"], json!({"servers":[]}));
            // An ungranted intent remains pending. No translated envelope or
            // adapter receipt should exist on either side of the connection.
            assert_eq!(final_state["runtime"]["pending_actions"][ACTION], action);
            assert!(final_state["dispatches"][ACTION].is_null());
            let bytes = fs::read(install.root().join("mcp-surface/ledger.cbor")).unwrap();
            let ledger: Value = coglet_types::decode_profile(&bytes)
                .unwrap()
                .deserialized()
                .unwrap();
            assert_eq!(ledger["records"], json!({}));
        } else if admitted {
            assert_eq!(
                final_state["dispatches"][ACTION]["accept"]["error"]["code"],
                "invalid_argument"
            );
        } else {
            assert!(final_state["dispatches"][ACTION]["accept"].is_null());
            assert!(final_state["supervisor_reads"][READ]["response"].is_null());
            if overgrant {
                // The helper advertises its catalog separately from its grant.
                // The same broader grant succeeds in "disable" when reviewed.
                assert!(final_state["surface_epochs"][MCP].is_null());
                assert_eq!(final_state["supervisor_reads"][READ]["attempted"], false);
            }
        }
    }

    /// This opt-in test exercises real Developer ID provenance and both real
    /// executables. It does not exercise AppKit prompts or admit a local server.
    #[test]
    #[ignore = "requires macOS, an existing Developer ID certificate and built SoftmaxMCPHost"]
    fn app_runtime_signed_attach_disable_expiry_and_parent_loss() {
        assert!(
            cfg!(target_os = "macos"),
            "signed app bootstrap requires macOS"
        );
        if let Some(root) = std::env::var_os("SOFTMAX_SIGNED_BOOTSTRAP_CHILD") {
            let root = PathBuf::from(root);
            let mode = std::env::var("SOFTMAX_SIGNED_BOOTSTRAP_MODE").unwrap();
            signed_session(&root.join("cogletd"), &root.join("SoftmaxMCPHost"), &mode);
            return;
        }
        let signing = std::env::var("SOFTMAX_MCP_SIGNING_IDENTITY")
            .expect("select existing Developer ID SHA-1");
        assert!(signing.len() == 40 && signing.bytes().all(|b| b.is_ascii_hexdigit()));
        let helper =
            std::env::var_os("SOFTMAX_MCP_HELPER").expect("provide built SoftmaxMCPHost path");
        let bundle = tempfile::Builder::new()
            .prefix("mcp-signed-")
            .tempdir()
            .unwrap();
        let contents = bundle.path().join("Proof.app/Contents");
        let helpers = contents.join("Helpers");
        let resources = contents.join("Resources");
        fs::create_dir_all(&helpers).unwrap();
        fs::create_dir_all(&resources).unwrap();
        fs::copy(helper, helpers.join("SoftmaxMCPHost")).unwrap();
        fs::copy(
            env!("CARGO_BIN_EXE_softmax-runtime"),
            helpers.join("cogletd"),
        )
        .unwrap();
        let install = Installation::new();
        fs::copy(&install.catalog, resources.join("mcp.catalog.v1.json")).unwrap();
        fs::write(resources.join("mcp.catalog.v1.sha256"), &install.pin).unwrap();
        sign(&helpers.join("cogletd"), &signing, "cogletd");
        sign(&helpers.join("SoftmaxMCPHost"), &signing, "SoftmaxMCPHost");
        let launcher = bundle.path().join("app-parent");
        fs::copy(std::env::current_exe().unwrap(), &launcher).unwrap();
        sign(&launcher, &signing, "com.softmax.app");
        let wrong = bundle.path().join("wrong-app-parent");
        fs::copy(std::env::current_exe().unwrap(), &wrong).unwrap();
        sign(&wrong, &signing, "com.softmax.unrelated");
        for mode in [
            "settings-metadata",
            "helper-overgrant",
            "disable",
            "expiry",
            "parent-loss",
            "wrong-pin",
            "wrong-bearer",
            "wrong-app-id",
            "helper-fault",
        ] {
            let executable = if mode == "wrong-app-id" {
                &wrong
            } else {
                &launcher
            };
            let mut child = Runtime(
                Command::new(executable)
                    .env("SOFTMAX_SIGNED_BOOTSTRAP_CHILD", &helpers)
                    .env("SOFTMAX_SIGNED_BOOTSTRAP_MODE", mode)
                    .args([
                        "--ignored",
                        "--exact",
                        "signed::app_runtime_signed_attach_disable_expiry_and_parent_loss",
                        "--nocapture",
                    ])
                    .spawn()
                    .unwrap(),
            );
            let until = Instant::now() + Duration::from_secs(30);
            loop {
                if let Some(status) = child.0.try_wait().unwrap() {
                    assert!(status.success(), "{mode}");
                    break;
                }
                assert!(Instant::now() < until, "{mode} timed out");
                thread::sleep(Duration::from_millis(25));
            }
        }
    }
}
