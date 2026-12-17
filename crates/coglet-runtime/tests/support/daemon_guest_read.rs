//! Exercise the production binary over an authenticated Unix socket.
use coglet_runtime::{
    ContractProfile, DurableStore, NativeSchedule, Runtime, RuntimeService, SurfaceBinding,
    SurfaceSession, cbor, digest,
};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream, process::ExitStatusExt},
    path::Path,
    process::{Child, Command},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const OWNER: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NEXT_OWNER: &str = "coglet:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const SURFACE: &str = "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const OP: &str = "expression.state";
const RESOURCE: &str = "display.face";
const URI: &str = "https://coglet.dev/spec/messages/expression.schema.json#/$defs/expression-state";
const REPLY: &str = "runtime.read_reply";
const PROFILE: ContractProfile = ContractProfile::Surface02;
const PRIVATE: &str = "private-schema-invalid-observation";

fn observation() -> Value {
    json!({"expression":"happy","intensity":123,"remaining_ms":456})
}

fn terminal(error: Option<&str>, time: u64) -> Value {
    let id = "a".repeat(32);
    let payload = error.map_or_else(
        || json!({"id":id,"ok":true,"snapshot":9,"value":observation()}),
        |code| json!({"id":id,"ok":false,"error":{"code":code,"message":"Guest read unavailable","retryable":false}}),
    );
    json!({
        "id": &digest(&cbor(&json!([REPLY, OWNER, id])).unwrap())[..32],
        "index":0,"sender":OWNER,
        "event":{"source":OWNER,"kind":REPLY,"seq":1,"logical_time":time,"payload":payload,
                 "correlation_id":"b".repeat(32)}
    })
}

fn program(error: Option<&str>, db_import: bool, two_reads: bool) -> Vec<u8> {
    fn escaped(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("\\{byte:02x}")).collect()
    }
    let request = |id: &str, correlation: &str| {
        cbor(
            &json!({"id":id.repeat(32),"surface":SURFACE,"capability":OP,"args":{},
                     "deadline":50_000_000,"correlation_id":correlation.repeat(32)}),
        )
        .unwrap()
    };
    let first = request("a", "b");
    let witness = request("e", "f");
    let timer = cbor(&json!({"id":"9".repeat(32),"at":50_000_000})).unwrap();
    let log =
        cbor(&json!({"level":"info","message":"guest verified exact terminal inbox","fields":{}}))
            .unwrap();
    let expected = format!("{}\n", terminal(error, 0));
    let (prefix, suffix) = expected.split_once("\"logical_time\":0").unwrap();
    let prefix = format!("{prefix}\"logical_time\":");
    let db = if db_import {
        r#"(import "coglet_v0" "db" (func (param i32 i32 i32 i32) (result i32)))"#
    } else {
        ""
    };
    let witness_call = if error == Some("invalid_argument") {
        String::new()
    } else {
        format!(
            "i32.const 4096 i32.const {} call $read drop
                 i32.const 4864 i32.const {} call $timer drop",
            witness.len(),
            timer.len()
        )
    };
    let second_read = if two_reads {
        format!("i32.const 4096 i32.const {} call $read drop", witness.len())
    } else {
        String::new()
    };
    // Match every byte of the JSONL. The daemon supplies the only dynamic
    // field, the wake's logical time, in the canonical CBOR input event.
    wat::parse_str(format!(r#"(module
      (import "coglet_v0" "read" (func $read (param i32 i32) (result i32)))
      (import "coglet_v0" "log" (func $log (param i32 i32) (result i32)))
      (import "coglet_v0" "timer" (func $timer (param i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "path_open"
        (func $open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "fd_read" (func $fd_read (param i32 i32 i32 i32) (result i32)))
      {db}
      (memory (export "memory") 1 2)
      (data (i32.const 1024) "{first}")
      (data (i32.const 2048) "inbox.jsonl")
      (data (i32.const 2059) "\6clogical_time")
      (data (i32.const 3072) "{prefix}")
      (data (i32.const 3584) "{suffix}")
      (data (i32.const 4096) "{witness}")
      (data (i32.const 4608) "{log}")
      (data (i32.const 4864) "{timer}")
      (func (export "abi_alloc") (param i32) (result i32) i32.const 8192)

      (func $equal (param $a i32) (param $b i32) (param $n i32) (result i32)
        (local $i i32)
        (loop $compare
          local.get $a local.get $i i32.add i32.load8_u
          local.get $b local.get $i i32.add i32.load8_u
          i32.ne if i32.const 0 return end
          local.get $i i32.const 1 i32.add local.tee $i
          local.get $n i32.lt_u br_if $compare)
        i32.const 1)

      (func $observe (param $event i32) (param $len i32)
        (local $cursor i32) (local $marker i32) (local $left i32)
        (local $time i64) (local $digits i32)
        local.get $event local.set $cursor
        (loop $find_key
          local.get $cursor i32.const 13 i32.add
          local.get $event local.get $len i32.add i32.ge_u if return end
          local.get $cursor i32.const 2059 i32.const 13 call $equal i32.eqz
          if
            local.get $cursor i32.const 1 i32.add local.set $cursor
            br $find_key
          end)
        local.get $cursor i32.const 13 i32.add local.tee $cursor
        i32.load8_u local.tee $marker i32.const 24 i32.lt_u
        if
          local.get $marker i64.extend_i32_u local.set $time
        else
          local.get $marker i32.const 27 i32.gt_u if return end
          i32.const 1 local.get $marker i32.const 24 i32.sub i32.shl local.set $left
          (loop $decode
            local.get $cursor i32.const 1 i32.add local.tee $cursor
            local.get $event local.get $len i32.add i32.ge_u if return end
            local.get $time i64.const 8 i64.shl
            local.get $cursor i32.load8_u i64.extend_i32_u i64.or local.set $time
            local.get $left i32.const 1 i32.sub local.tee $left br_if $decode)
        end
        i32.const 6144 local.set $digits
        (loop $decimal
          local.get $digits i32.const 1 i32.sub local.tee $digits
          local.get $time i64.const 10 i64.rem_u i32.wrap_i64 i32.const 48 i32.add i32.store8
          local.get $time i64.const 10 i64.div_u local.tee $time i64.eqz i32.eqz
          br_if $decimal)

        i32.const 4 i32.const 0 i32.const 2048 i32.const 11 i32.const 0
        i64.const 2 i64.const 0 i32.const 0 i32.const 32 call $open if return end
        i32.const 40 i32.const 5120 i32.store
        i32.const 44 i32.const 768 i32.store
        i32.const 32 i32.load i32.const 40 i32.const 1 i32.const 48 call $fd_read if return end
        i32.const 48 i32.load i32.const {prefix_len} i32.const {suffix_len} i32.add
        i32.const 6144 local.get $digits i32.sub i32.add i32.ne if return end
        i32.const 5120 i32.const 3072 i32.const {prefix_len} call $equal i32.eqz if return end
        i32.const {inbox_digits} local.get $digits i32.const 6144 local.get $digits i32.sub
        call $equal i32.eqz if return end
        i32.const {inbox_digits} i32.const 6144 local.get $digits i32.sub i32.add
        i32.const 3584 i32.const {suffix_len} call $equal i32.eqz if return end
        i32.const 4608 i32.const {log_len} call $log drop
        {witness_call})

      (func (export "handle") (param $events i32) (param $len i32) (param $step i64)
         (param i64 i64) (result i32)
        local.get $step i64.eqz
        if i32.const 1024 i32.const {first_len} call $read drop {second_read} end
        local.get $step i64.const 1 i64.eq
        if local.get $events local.get $len call $observe end
        i32.const 0))"#,
        first = escaped(&first), first_len = first.len(),
        prefix = escaped(prefix.as_bytes()), prefix_len = prefix.len(),
        suffix = escaped(suffix.as_bytes()), suffix_len = suffix.len(),
        inbox_digits = 5120 + prefix.len(), witness = escaped(&witness),
        log = escaped(&log), log_len = log.len(), timer = escaped(&timer),
    )).unwrap()
}

// Compile the public SDK fixture, never replace it with expected-byte WAT.
fn compiled_sdk_setup() -> Value {
    static WASM: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let wasm = WASM.get_or_init(|| {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let work = tempfile::tempdir().unwrap();
        fs::copy(repo.join("Cargo.lock"), work.path().join("Cargo.lock")).unwrap();
        fs::write(
            work.path().join("Cargo.toml"),
            format!(
                r#"
[package]
name = "read-reply-qualification"
version = "0.0.0"
edition = "2024"
[lib]
path = "{}/sdk/guest-rust/tests/explicit_state/read_reply.rs"
crate-type = ["cdylib"]
[dependencies]
coglet-guest-rust = {{ path = "{}/sdk/guest-rust", features = ["async-read"] }}
coglet-types = {{ path = "{}/crates/coglet-types", default-features = false }}
"#,
                repo.display(),
                repo.display(),
                repo.display()
            ),
        )
        .unwrap();
        // A private target avoids contending with the outer Cargo test build.
        // Resolve only the guest target: unfiltered metadata also downloads
        // unrelated platform dependencies (e.g. half's SPIR-V-only crunchy).
        // Both resolution and compilation must remain offline.
        for args in [
            vec![
                "metadata",
                "--offline",
                "--format-version",
                "1",
                "--filter-platform",
                "wasm32-wasip1",
            ],
            vec![
                "rustc",
                "--offline",
                "--locked",
                "--release",
                "--target",
                "wasm32-wasip1",
                "--lib",
                "--",
                "-C",
                "link-arg=--max-memory=16777216",
            ],
        ] {
            let output = Command::new(env!("CARGO"))
                .arg(args[0])
                .arg("--manifest-path")
                .arg(work.path().join("Cargo.toml"))
                .args(&args[1..])
                .env("CARGO_TARGET_DIR", work.path().join("target"))
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "compiled SDK guest required: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let raw = fs::read(
            work.path()
                .join("target/wasm32-wasip1/release/read_reply_qualification.wasm"),
        )
        .unwrap();
        coglet_engine::nancanon::canonicalize(&raw).unwrap().0
    });
    let mut setup = setup_with_program(wasm.clone());
    setup["manifest"]["budgets"]["memory_pages"] = json!(256);
    setup["manifest"]["budgets"]["compute"] = json!(50_000_000);
    setup["manifest"]["budgets"]["host_bytes"] = json!(1_000_000);
    setup
}

fn setup(error: Option<&str>, db_import: bool) -> Value {
    setup_with_program(program(error, db_import, false))
}

fn setup_with_program(wasm: Vec<u8>) -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["contract_profile"] = json!("surface-0.2");
    let manifest = &mut setup["manifest"];
    manifest["id"] = json!(OWNER);
    manifest["version"] = json!("1.2");
    manifest["execution_profile"] = json!("guest-read-1.2");
    manifest["subscriptions"] = json!([]);
    manifest["required_capabilities"] = json!([OP]);
    manifest["exclusive_outputs"] = json!([RESOURCE]);
    manifest["budgets"]["compute_mode"] = json!(coglet_engine_wamr::COMPUTE_MODE);
    manifest["budgets"]["compute"] = json!(100_000);
    manifest["budgets"]["memory_pages"] = json!(2);
    manifest["budgets"]["wall_time_us"] = json!(1_000_000);
    manifest["budgets"]["host_bytes"] = json!(100_000);
    setup["initial_timers"] = json!([{"id":"d".repeat(32),"at":0}]);
    setup["initial_effect_ids"]["timers"] = json!(["d".repeat(32)]);
    let revision = &mut setup["initial_files"];
    revision["/code/bin/step.wasm"] = json!(hex::encode(&wasm));
    let before = hex::decode(revision["/code/build/provenance.cbor"].as_str().unwrap()).unwrap();
    let mut provenance: Value = coglet_types::decode_profile(&before)
        .unwrap()
        .deserialized()
        .unwrap();
    provenance["rewritten_sha256"] = json!(digest(&wasm));
    revision["/code/build/provenance.cbor"] = json!(hex::encode(cbor(&provenance).unwrap()));
    setup["native_schedule"] = json!({"trace_id":setup["inputs"]["trace_id"],"seed":7,
                                    "runtime_bytes":8_388_608,"stack_bytes":65_536});
    setup
}

struct Daemon {
    dir: tempfile::TempDir,
    setup: Value,
    child: Option<Child>,
}

impl Daemon {
    fn new(setup: Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path();
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(
            parent.join("setup.json"),
            serde_json::to_vec(&setup).unwrap(),
        )
        .unwrap();
        let binding = json!({"surface":SURFACE,"permitted_coglets":[OWNER,NEXT_OWNER]});
        fs::write(
            parent.join("binding.json"),
            serde_json::to_vec(&binding).unwrap(),
        )
        .unwrap();
        Self {
            dir,
            setup,
            child: None,
        }
    }

    fn command(&self, socket: &Path) -> Command {
        let parent = self.dir.path();
        let mut command = Command::new(env!("CARGO_BIN_EXE_cogletd"));
        command
            .arg("--surface-service-socket")
            .arg(socket)
            .arg(parent.join("binding.json"))
            .arg(unsafe { libc::geteuid() }.to_string())
            .arg(parent.join("state.wal"))
            .arg(parent.join("setup.json"))
            .args(["--contract-profile", "surface-0.2"]);
        command
    }

    fn start(&mut self) -> UnixStream {
        let parent = self.dir.path();
        let stderr = File::options()
            .append(true)
            .create(true)
            .open(parent.join("stderr"))
            .unwrap();
        self.child = Some(
            self.command(&parent.join("surface.sock"))
                .stderr(stderr)
                .spawn()
                .unwrap(),
        );
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(stream) = UnixStream::connect(parent.join("surface.sock")) {
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                return stream;
            }
            let running = self.child.as_mut().unwrap().try_wait().unwrap().is_none();
            assert!(
                running && Instant::now() < until,
                "daemon startup: {}",
                self.stderr()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn stderr(&self) -> String {
        fs::read_to_string(self.dir.path().join("stderr")).unwrap_or_default()
    }

    fn kill(&mut self) {
        let mut child = self.child.take().unwrap();
        child.kill().unwrap();
        assert_eq!(
            child.wait().unwrap().signal(),
            Some(libc::SIGKILL),
            "{}",
            self.stderr()
        );
        fs::remove_file(self.dir.path().join("surface.sock")).unwrap();
    }

    fn wal(&self) -> DurableStore {
        assert!(self.child.is_none());
        DurableStore::open(&self.dir.path().join("state.wal")).unwrap()
    }

    fn assert_completed(&self, error: Option<&str>, without_authority: bool) {
        let shadow = self.wal();
        let records = shadow.records();
        assert_eq!(
            records.len(),
            if error.is_none() { 3 } else { 2 },
            "{}",
            self.stderr()
        );
        assert_eq!(records[0]["calls"][0]["result"], 0);
        assert_eq!(
            records[0]["read_context"]["sources"][SURFACE]["pin"]["epoch"],
            1
        );
        let followup = &records[1];
        assert_eq!(followup["status"], "committed");
        assert_eq!(followup["events"].as_array().unwrap().len(), 1);
        let wake = &followup["events"][0];
        assert_eq!(wake["kind"], "runtime.inbox");
        let expected = terminal(error, wake["logical_time"].as_u64().unwrap());
        let inbox = format!("{expected}\n");
        assert_eq!(wake["payload"], json!({"id":expected["id"],"index":0}));
        assert_eq!(followup["boundary"].as_array().unwrap().len(), 1);
        assert_eq!(followup["boundary"][0]["method"], REPLY);
        assert_eq!(
            followup["boundary"][0]["after"],
            hex::encode(inbox.as_bytes())
        );
        assert_eq!(
            followup["calls"][0]["op"], "log",
            "guest did not verify the exact inbox bytes"
        );
        assert_eq!(followup["calls"][0]["result"], 0);
        if without_authority {
            assert_eq!(followup["read_context"]["sources"], json!({}));
            assert_eq!(followup["grants"], json!([]));
        }
        if error.is_none() || without_authority {
            assert_eq!(followup["calls"][1]["op"], "read");
            assert_eq!(
                followup["calls"][1]["result"],
                if without_authority { 2 } else { 0 }
            );
            let timer = &followup["calls"][2];
            assert_eq!(timer["op"], "timer");
            assert_eq!(timer["result"], if without_authority { 2 } else { 0 });
            if without_authority {
                assert_eq!(followup["timers"], json!([]));
                assert!(
                    !shadow.state().unwrap()["runtime"]["ledger"]["timers"]
                        .as_array()
                        .unwrap()
                        .contains(&timer["argument"]["id"])
                );
            } else {
                assert_eq!(followup["timers"], json!([timer["argument"]]));
            }
        } else {
            assert_eq!(followup["calls"].as_array().unwrap().len(), 1);
        }
        let state = shadow.state().unwrap();
        assert!(state.get("guest_read_attempts").is_none());
        assert!(state.get("guest_read_preparations").is_none());
        assert_eq!(state["runtime"]["reads"]["pending"], json!({}));
        assert!(
            !hex::decode(followup["boundary"][0]["after"].as_str().unwrap())
                .unwrap()
                .windows(PRIVATE.len())
                .any(|slice| slice == PRIVATE.as_bytes())
        );
        let hashes: Vec<_> = records
            .iter()
            .map(|r| r["output_hash"].as_str().unwrap().to_owned())
            .collect();
        drop(shadow);
        let service =
            RuntimeService::open(&self.dir.path().join("state.wal"), &self.setup, 128).unwrap();
        let trace = &self.setup["inputs"]["trace_id"];
        let archive = service
            .export_guest_read_archive(trace, &|owner, actual| {
                assert_eq!(owner, OWNER);
                assert_eq!(actual, trace);
                Ok(())
            })
            .unwrap();
        drop(service);
        assert_eq!(
            Runtime::replay_guest_read_archive(&archive, &digest(&archive), PROFILE).unwrap(),
            hashes
        );
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if std::thread::panicking() {
            eprintln!("cogletd stderr:\n{}", self.stderr());
        }
    }
}

fn send(stream: &mut UnixStream, kind: &str, body: Value) {
    let bytes = cbor(&json!({"type":kind,"body":body})).unwrap();
    stream
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .unwrap();
    stream.write_all(&bytes).unwrap();
}

fn recv(stream: &mut UnixStream) -> (Vec<u8>, Value) {
    let mut len = [0; 4];
    stream.read_exact(&mut len).unwrap();
    let len = u32::from_be_bytes(len) as usize;
    assert!(len <= 1_048_576);
    let mut bytes = vec![0; len];
    stream.read_exact(&mut bytes).unwrap();
    let message = coglet_types::decode_profile(&bytes)
        .unwrap()
        .deserialized()
        .unwrap();
    (bytes, message)
}

fn hello(stream: &mut UnixStream) {
    send(
        stream,
        "hello",
        json!({"surface":SURFACE,"offer":{"versions":["0.2"]},
                                "clock":1000,"correlation_id":"1".repeat(32)}),
    );
    let (_, reply) = recv(stream);
    assert_eq!(reply["type"], "hello_reply");
    assert_eq!(reply["body"]["selection"]["version"], "0.2");
}

fn grant(stream: &mut UnixStream, epoch: u64, owner: Option<&str>) {
    let entries = owner.map(|owner| {
        json!({"coglet":owner,"operations":[OP],
                                          "resources":[RESOURCE],"expires":10_000_000})
    });
    send(
        stream,
        "grants",
        json!({"epoch":epoch,"entries":entries.into_iter().collect::<Vec<_>>(),
                                 "correlation_id":"3".repeat(32)}),
    );
}

fn expect_read(stream: &mut UnixStream, correlation: &str) -> Vec<u8> {
    loop {
        let (bytes, request) = recv(stream);
        if request["type"] == "health" {
            continue;
        }
        assert_eq!(request["type"], "read", "{request}");
        assert_eq!(request["body"]["correlation_id"], correlation.repeat(32));
        assert_eq!(request["body"]["capability"], OP);
        assert_eq!(request["body"]["args"], json!({}));
        return bytes;
    }
}

fn start_read(stream: &mut UnixStream) -> Vec<u8> {
    hello(stream);
    send(
        stream,
        "capabilities",
        json!({"revision":1,"clock":1000,
        "entries":[{"name":"expression.control","events":[],"reads":[OP],"actions":[],
                    "exclusive":[RESOURCE],"schemas":{OP:URI}}],
        "correlation_id":"2".repeat(32)}),
    );
    grant(stream, 1, Some(OWNER));
    expect_read(stream, "b")
}

fn reply(stream: &mut UnixStream, correlation: &str, value: Value) {
    send(
        stream,
        "read_reply",
        json!({"correlation_id":correlation.repeat(32),"ok":true,
                                    "snapshot":9,"value":value}),
    );
}

fn barrier_without_read(stream: &mut UnixStream, correlation: &str) {
    send(
        stream,
        "health",
        json!({"state":"ready","clock":1000,"pending":0,
                                 "correlation_id":correlation.repeat(32)}),
    );
    loop {
        let (_, message) = recv(stream);
        assert_eq!(
            message["type"], "health",
            "unexpected additional request: {message}"
        );
        if message["body"]["correlation_id"] == correlation.repeat(32) {
            return;
        }
    }
}

fn compiled_run(negative: bool) -> Daemon {
    let mut daemon = Daemon::new(compiled_sdk_setup());
    let mut adapter = daemon.start();
    start_read(&mut adapter);
    if negative {
        reply(&mut adapter, "b", json!({"secret":PRIVATE}));
    } else {
        reply(&mut adapter, "b", observation());
        expect_read(&mut adapter, "f");
        reply(&mut adapter, "f", observation());
    }
    barrier_without_read(&mut adapter, "4");
    barrier_without_read(&mut adapter, "5");
    daemon.kill();
    let wal = daemon.wal();
    let records = wal.records();
    assert_eq!(records.len(), if negative { 2 } else { 3 });
    let record = &records[1];
    assert_eq!(record["status"], "committed", "{record}");
    assert_eq!(
        record["output_files"]["/data/read_result.txt"],
        hex::encode(if negative {
            "invalid_argument"
        } else {
            "positive"
        })
    );
    let cursor = hex::decode(
        record["output_files"]["/data/read_reply_cursor.cbor"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let cursor: Value = coglet_types::decode_profile(&cursor)
        .unwrap()
        .deserialized()
        .unwrap();
    assert_eq!(cursor["index"], 1);
    let calls = record["calls"].as_array().unwrap();
    if negative {
        assert!(calls.is_empty(), "negative must not resample: {calls:?}");
        let inbox =
            hex::decode(record["input_files"]["/data/inbox.jsonl"].as_str().unwrap()).unwrap();
        assert!(
            !inbox
                .windows(PRIVATE.len())
                .any(|w| w == PRIVATE.as_bytes())
        );
    } else {
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["op"], "read");
        assert_eq!(calls[0]["result"], 0);
        let request = coglet_types::staged_read::Request::decode(
            &hex::decode(calls[0]["argument_hex"].as_str().unwrap()).unwrap(),
        )
        .unwrap();
        assert_eq!(request.id, "e".repeat(32));
        assert_eq!(request.correlation_id, "f".repeat(32));
        assert_eq!(request.surface, SURFACE);
        assert_eq!(request.capability, OP);
        assert!(request.args.is_empty());
    }
    drop(wal);
    daemon
}

#[test]
fn compiled_sdk_guest_aborts_after_consume_without_cursor_advance() {
    let mut daemon = Daemon::new(compiled_sdk_setup());
    let mut adapter = daemon.start();
    start_read(&mut adapter);
    let mut unexpected = observation();
    unexpected["intensity"] = json!(124);
    reply(&mut adapter, "b", unexpected);
    barrier_without_read(&mut adapter, "4");
    barrier_without_read(&mut adapter, "5");
    daemon.kill();
    let wal = daemon.wal();
    let records = wal.records();
    assert_eq!(records.len(), 2);
    assert_ne!(records[1]["status"], "committed");
    assert!(records[1]["output_files"]["/data/read_reply_cursor.cbor"].is_null());
    assert!(records[1]["output_files"]["/data/read_result.txt"].is_null());
    assert!(records[1]["reads"].as_array().is_none_or(|v| v.is_empty()));
}

#[test]
fn compiled_sdk_guest_consumes_positive_reply_and_stages_exact_followup() {
    compiled_run(false);
}

#[test]
fn compiled_sdk_guest_consumes_sanitized_negative_without_resampling() {
    compiled_run(true);
}

#[test]
fn reopened_private_archive_reexecutes_compiled_sdk_guest_with_zero_adapter_io() {
    let daemon = compiled_run(false);
    // The adapter socket and process are gone before the archive is opened.
    let hashes: Vec<_> = daemon
        .wal()
        .records()
        .iter()
        .map(|r| r["output_hash"].as_str().unwrap().to_owned())
        .collect();
    let service =
        RuntimeService::open(&daemon.dir.path().join("state.wal"), &daemon.setup, 128).unwrap();
    let trace = &daemon.setup["inputs"]["trace_id"];
    let archive = service
        .export_guest_read_archive(trace, &|owner, actual| {
            assert_eq!(owner, OWNER);
            assert_eq!(actual, trace);
            Ok(())
        })
        .unwrap();
    drop(service);
    assert_eq!(
        Runtime::replay_guest_read_archive(&archive, &digest(&archive), PROFILE).unwrap(),
        hashes
    );
}

#[test]
fn daemon_guest_read_exact_inbox_drives_followup_and_offline_replay() {
    let mut daemon = Daemon::new(setup(None, false));
    let mut adapter = daemon.start();
    start_read(&mut adapter);
    reply(&mut adapter, "b", observation());
    expect_read(&mut adapter, "f");
    reply(&mut adapter, "f", observation());
    barrier_without_read(&mut adapter, "4");
    daemon.kill();
    daemon.assert_completed(None, false);
}

#[test]
fn daemon_guest_read_sigkill_then_sanitized_completion_without_new_grant() {
    let mut daemon = Daemon::new(setup(Some("unavailable"), false));
    let mut adapter = daemon.start();
    let exposed = start_read(&mut adapter);
    daemon.kill();
    drop(adapter);
    {
        let wal = daemon.wal();
        assert_eq!(wal.records().len(), 1);
        let saved = &wal.state().unwrap()["guest_read_attempts"]["a".repeat(32)];
        assert_eq!(saved["frame"], hex::encode(exposed));
        assert!(
            wal.state()
                .unwrap()
                .get("guest_read_preparations")
                .is_none()
        );
    }
    let mut adapter = daemon.start();
    hello(&mut adapter);
    barrier_without_read(&mut adapter, "4");
    barrier_without_read(&mut adapter, "5");
    daemon.kill();
    daemon.assert_completed(Some("unavailable"), true);
}

fn negative_cut(error: &str, new_grant: Option<Option<&str>>) {
    let mut daemon = Daemon::new(setup(Some(error), false));
    let mut adapter = daemon.start();
    start_read(&mut adapter);
    if let Some(owner) = new_grant {
        grant(&mut adapter, 2, owner);
    }
    reply(&mut adapter, "b", json!({"secret":PRIVATE}));
    barrier_without_read(&mut adapter, "4");
    barrier_without_read(&mut adapter, "5");
    daemon.kill();
    daemon.assert_completed(Some(error), new_grant.is_some());
}

#[test]
fn daemon_guest_read_revoke_sanitizes_late_reply_and_wakes_guest() {
    negative_cut("permission_denied", Some(None));
}

#[test]
fn daemon_guest_read_owner_cut_sanitizes_late_reply_and_wakes_guest() {
    negative_cut("permission_denied", Some(Some(NEXT_OWNER)));
}

#[test]
fn daemon_guest_read_schema_cut_sanitizes_invalid_reply_and_wakes_guest() {
    negative_cut("invalid_argument", None);
}

#[test]
fn native_guest_read_refuses_negative_wake_with_materialized_positive_behind_it() {
    // Drive the production SurfaceSession and WAMR with explicit pump calls
    // so the two authenticated replies arrive before the ordinary batch runs.
    let mut setup = setup_with_program(program(Some("invalid_argument"), false, true));
    setup["manifest"]["budgets"]["max_events"] = json!(1);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.wal");
    let mut runtime = RuntimeService::open(&path, &setup, 128).unwrap();
    runtime
        .enable_native(NativeSchedule {
            trace_id: setup["inputs"]["trace_id"].as_str().unwrap().into(),
            seed: 7,
            runtime_bytes: 8_388_608,
            stack_bytes: 65_536,
        })
        .unwrap();
    let service = Arc::new(Mutex::new(runtime));
    let mut adapter = SurfaceSession::with_service(
        SurfaceBinding::new(SURFACE.into(), vec![OWNER.into()]).unwrap(),
        service.clone(),
    )
    .unwrap();
    let now = || service.lock().unwrap().supervised_now().unwrap();
    let send = |adapter: &mut SurfaceSession, kind: &str, body: Value| {
        let wire = cbor(&json!({"type":kind,"body":body})).unwrap();
        assert_eq!(adapter.send(&wire, now()), 0, "{kind}");
    };
    let grant = |adapter: &mut SurfaceSession, epoch, enabled| {
        let entries = if enabled {
            json!([{"coglet":OWNER,"operations":[OP],"resources":[RESOURCE],"expires":10_000_000}])
        } else {
            json!([])
        };
        send(
            adapter,
            "grants",
            json!({"epoch":epoch,"entries":entries,"correlation_id":"3".repeat(32)}),
        );
    };
    send(
        &mut adapter,
        "hello",
        json!({"surface":SURFACE,"offer":{"versions":["0.2"]},
                                      "clock":1000,"correlation_id":"1".repeat(32)}),
    );
    assert!(adapter.pop().is_some());
    send(
        &mut adapter,
        "capabilities",
        json!({"revision":1,"clock":1000,
        "entries":[{"name":"expression.control","events":[],"reads":[OP],"actions":[],
                    "exclusive":[RESOURCE],"schemas":{OP:URI}}],
        "correlation_id":"2".repeat(32)}),
    );
    grant(&mut adapter, 1, true);
    adapter.pump_dispatch(now()).unwrap();
    for correlation in ["b", "f"] {
        let bytes = adapter
            .pop()
            .expect("initial guest read was not dispatched");
        let request: Value = coglet_types::decode_profile(&bytes)
            .unwrap()
            .deserialized()
            .unwrap();
        assert_eq!(request["type"], "read");
        assert_eq!(request["body"]["correlation_id"], correlation.repeat(32));
    }
    // This direct router fixture is ordinary, not private speech ingress:
    // speech.* requires an authenticated owner lease under the private feature.
    let ordinary = json!({"source":SURFACE,"kind":"test.echo","seq":0,
        "logical_time":now(),"payload":{"text":"ordinary"},"correlation_id":"7".repeat(32)});
    service.lock().unwrap().enqueue(ordinary.clone()).unwrap();
    for (correlation, value) in [("b", json!({"secret":PRIVATE})), ("f", observation())] {
        send(
            &mut adapter,
            "read_reply",
            json!({"correlation_id":correlation.repeat(32),
                                               "ok":true,"snapshot":9,"value":value}),
        );
    }
    assert_eq!(service.lock().unwrap().queued(), 3);
    adapter.pump_dispatch(now()).unwrap();
    let trace = &setup["inputs"]["trace_id"];
    let authorize = |owner: &Value, actual: &Value| {
        assert_eq!(owner, OWNER);
        assert_eq!(actual, trace);
        Ok(())
    };
    {
        let runtime = service.lock().unwrap();
        assert_eq!(runtime.queued(), 2);
        let records = runtime.guest_read_records(trace, &authorize).unwrap();
        assert_eq!(records.len(), 2);
        let prefix = &records[1];
        assert_eq!(prefix["status"], "committed");
        assert_eq!(prefix["events"], json!([ordinary]));
        assert_eq!(prefix["boundary"].as_array().unwrap().len(), 2);
        let inbox =
            hex::decode(prefix["input_files"]["/data/inbox.jsonl"].as_str().unwrap()).unwrap();
        let messages: Vec<Value> = std::str::from_utf8(&inbox)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(messages.len(), 2);
        assert_eq!(
            messages[0]["event"]["payload"]["error"]["code"],
            "invalid_argument"
        );
        assert_eq!(messages[1]["event"]["payload"]["value"], observation());
    }
    grant(&mut adapter, 2, false);
    let before = fs::read(&path).unwrap();
    adapter.pump_dispatch(now()).unwrap();
    assert_eq!(
        fs::read(&path).unwrap(),
        before,
        "authority-free pump entered guest custody"
    );
    assert_eq!(service.lock().unwrap().queued(), 2);
    assert!(adapter.pop().is_none());

    grant(&mut adapter, 3, true);
    adapter.pump_dispatch(now()).unwrap();
    adapter.pump_dispatch(now()).unwrap();
    let runtime = service.lock().unwrap();
    assert_eq!(runtime.queued(), 0);
    let records = runtime.guest_read_records(trace, &authorize).unwrap();
    for (step, index) in [(2, 0), (3, 1)] {
        assert_eq!(records[step]["events"][0]["kind"], "runtime.inbox");
        assert_eq!(records[step]["events"][0]["payload"]["index"], index);
        assert_eq!(records[step]["grants"], json!([OP]));
    }
}

#[test]
fn daemon_guest_read_activation_requires_opt_in_and_rejects_db_mix() {
    let mut no_profile = setup(None, false);
    no_profile["manifest"]
        .as_object_mut()
        .unwrap()
        .remove("execution_profile");
    let mut default = no_profile.clone();
    default["manifest"]["version"] = json!("1.0");
    let mut db_profile = no_profile.clone();
    db_profile["manifest"]["version"] = json!("1.1");
    db_profile["manifest"]["database"] =
        json!({"schema_min":1,"schema_max":1,"catalog_hash":"0".repeat(64)});
    let mut mixed_state = setup(None, false);
    mixed_state["initial_db_revision"] = json!(0);
    let mut no_schedule = setup(None, false);
    no_schedule
        .as_object_mut()
        .unwrap()
        .remove("native_schedule");
    for (setup, error) in [
        (no_profile, "execution_profile"),
        (no_schedule, "requires explicit native_schedule"),
        (default, "unqualified"),
        (
            db_profile,
            "database targets require databasestep execution",
        ),
        (mixed_state, "combined database and guest read profiles"),
        (self::setup(None, true), "unqualified"),
    ] {
        let daemon = Daemon::new(setup);
        // Bound a regression that reaches listener bind.
        let socket = daemon.dir.path().join("absent/parent/surface.sock");
        let output = daemon.command(&socket).output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.to_lowercase().contains(error), "{stderr}");
        assert!(!socket.exists());
    }
}
