//! Helpers for the real daemon qualification; no seeded runtime or Git execution.
use super::*;
use std::{
    io::Write,
    os::unix::fs::OpenOptionsExt,
    process::{Child, Command, Stdio},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
};

pub fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
pub fn correlation(n: u64) -> String {
    format!("{n:032x}")
}
pub fn request(hub: &SecretKey, coglet: &str, n: u64, method: &str, params: Value) -> Value {
    json!({"correlation_id":correlation(n),"method":method,"target":coglet,"params":params,
        "context":{"actor":format!("hub:{}",hub.public())},"timeout_ms":10000})
}
pub fn files(coglet: &str) -> BTreeMap<String, String> {
    files_with_marker(coglet, "native-tail-guest")
}
pub fn files_with_marker(coglet: &str, marker: &str) -> BTreeMap<String, String> {
    assert!(matches!(marker, "native-tail-guest" | "native-next-guest"));
    // A real WASI fd_write from the installed guest. A 20 KiB marker makes the
    // canonical JSONL stream exceed 32768 bytes, requiring multiple wire chunks.
    let wasm = wat::parse_str(r#"(module
      (import "wasi_snapshot_preview1" "fd_write" (func $write (param i32 i32 i32 i32) (result i32)))
      (memory (export "memory") 1 2)
      (data (i32.const 1024) "native-tail-guest\n")
      (func (export "abi_alloc") (param i32) (result i32) i32.const 32768)
      (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
        i32.const 64 i32.const 1024 i32.store
        i32.const 68 i32.const 20000 i32.store
        i32.const 1 i32.const 64 i32.const 1 i32.const 88 call $write drop
        i32.const 0))"#.replace("native-tail-guest", marker)).unwrap();
    let record = json!({"version":"2.0","source_tree":"aa".repeat(32),"recipe_sha256":"bb".repeat(32),"policy_sha256":"cc".repeat(32),"transform_sha256":"dd".repeat(32),"original_sha256":hash(&wasm),"rewritten_sha256":hash(&wasm)});
    let manifest = json!({"version":"1.0","id":coglet,"subscriptions":["speech.start"],"required_capabilities":["speech.start"],"exclusive_outputs":["audio.mic","audio.speaker"],"budgets":{"compute":10000,"compute_mode":coglet_engine_wamr::COMPUTE_MODE,"memory_pages":2,"wall_time_us":2000000,"max_events":16,"host_bytes":262144}});
    BTreeMap::from([
        ("bin/step.wasm".into(), hex::encode(wasm)),
        (
            "build/provenance.cbor".into(),
            hex::encode(wire::encode(&record).unwrap()),
        ),
        (
            "manifest.json".into(),
            hex::encode(serde_json::to_vec(&manifest).unwrap()),
        ),
    ])
}
pub fn patch(
    key: &SecretKey,
    coglet: &str,
    files: &BTreeMap<String, String>,
    tree: &str,
) -> Vec<u8> {
    patch_at(key, coglet, files, tree, None, 5)
}
pub fn patch_at(
    key: &SecretKey,
    coglet: &str,
    files: &BTreeMap<String, String>,
    tree: &str,
    base: Option<&str>,
    generation: u64,
) -> Vec<u8> {
    let changes: Vec<_> = files
        .iter()
        .map(|(path, bytes)| json!({"path":path,"bytes":bytes}))
        .collect();
    let mut value = json!({"revision":tree,"generation":generation,"files":changes,"signature":"00".repeat(64)});
    if let Some(base) = base {
        value["base"] = json!(base);
    }
    let parsed = coglet_proto::manage_patch::Patch::from_value(value.clone()).unwrap();
    value["signature"] = json!(hex::encode(
        key.sign(&parsed.preimage(&key.public().to_string(), coglet).unwrap())
            .to_bytes()
    ));
    wire::encode(&value).unwrap()
}
pub fn identity(path: &Path, key: &SecretKey) {
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .unwrap()
        .write_all(&key.to_bytes())
        .unwrap();
}
pub struct Daemon {
    child: Child,
    log: PathBuf,
}
impl Daemon {
    pub fn spawn(config: &Path, log: &Path) -> Self {
        Self {
            child: Command::new(env!("CARGO_BIN_EXE_cogletd"))
                .arg("--router-service")
                .arg(config)
                .env("TOKIO_WORKER_THREADS", "2")
                .stdout(Stdio::null())
                .stderr(std::fs::File::create(log).unwrap())
                .spawn()
                .unwrap(),
            log: log.to_owned(),
        }
    }
    pub fn alive(&mut self) {
        if let Some(status) = self.child.try_wait().unwrap() {
            panic!(
                "actual cogletd exited {status}; stderr: {}",
                std::fs::read_to_string(&self.log).unwrap()
            );
        }
    }
    /// A configured host deliberately exits after an uncertain provider call.
    /// Qualify the native peer's actual terminal close separately from SIGKILL.
    #[allow(dead_code)] // Shared helper also compiles in the tail-only target.
    pub async fn finish_peer_close(&mut self) {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(status) = self.child.try_wait().unwrap() {
                    assert_eq!(status.code(), Some(1));
                    assert!(
                        std::fs::read_to_string(&self.log)
                            .unwrap()
                            .contains("hub transport: closed by peer: 0")
                    );
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("native peer observes configured host terminal close");
    }
    pub fn kill(&mut self) {
        use std::os::unix::process::ExitStatusExt;
        self.child.kill().unwrap();
        assert_eq!(self.child.wait().unwrap().signal(), Some(libc::SIGKILL));
    }
}
impl Drop for Daemon {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!(
                "actual cogletd stderr: {}",
                std::fs::read_to_string(&self.log).unwrap_or_default()
            );
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
pub async fn session(hub: &MockHub, device: iroh::EndpointId, child: &mut Daemon) -> Session {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            child.alive();
            if let Some(s) = hub.session(device).await {
                return s;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("actual cogletd connects")
}
pub fn catalog() -> Value {
    json!([{"name":"speech.control","events":["speech.start"],"reads":[],"actions":[],"exclusive":["audio.mic","audio.speaker"],"schemas":{"speech.start":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-start"}}])
}
async fn send(link: &mut UnixStream, kind: &str, body: Value) {
    let raw = coglet_runtime::cbor(&json!({"type":kind,"body":body})).unwrap();
    link.write_u32(raw.len() as u32).await.unwrap();
    link.write_all(&raw).await.unwrap();
}
pub async fn event(path: &Path, surface: &str, coglet: &str, epoch: u64, seq: u64) -> UnixStream {
    let mut link = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match UnixStream::connect(path).await {
                Ok(link) => break link,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                    ) =>
                {
                    tokio::time::sleep(Duration::from_millis(10)).await
                }
                Err(e) => panic!("adapter connect: {e}"),
            }
        }
    })
    .await
    .expect("daemon adapter readiness");
    send(&mut link,"hello",json!({"surface":surface,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"a".repeat(32)})).await;
    let n = link.read_u32().await.unwrap();
    assert!(n <= 1_048_576);
    let mut bytes = vec![0; n as usize];
    link.read_exact(&mut bytes).await.unwrap();
    let hello: Value = coglet_types::decode("surface-message", &bytes)
        .unwrap()
        .deserialized()
        .unwrap();
    assert_eq!(hello["type"], "hello_reply", "{hello}");
    send(
        &mut link,
        "capabilities",
        json!({"revision":1,"clock":1100,"entries":catalog(),"correlation_id":"b".repeat(32)}),
    )
    .await;
    send(&mut link,"grants",json!({"epoch":epoch,"entries":[{"coglet":coglet,"operations":["speech.start"],"resources":["audio.mic","audio.speaker"],"expires":100_000_000}],"correlation_id":"c".repeat(32)})).await;
    send(&mut link,"event",json!({"source":surface,"seq":seq,"logical_time":2000+seq,"kind":"speech.start","payload":{"utterance":correlation(seq),"position_ms":0},"correlation_id":correlation(seq)})).await;
    let health_id = correlation(0x1000 + seq);
    send(
        &mut link,
        "health",
        json!({"state":"ready","clock":3000+seq,"pending":0,"correlation_id":health_id}),
    )
    .await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let n = link.read_u32().await.unwrap();
            assert!(n <= 1_048_576);
            let mut raw = vec![0; n as usize];
            link.read_exact(&mut raw).await.unwrap();
            let frame: Value = coglet_types::decode("surface-message", &raw)
                .unwrap()
                .deserialized()
                .unwrap();
            assert_ne!(frame["type"], "error", "adapter refused input: {frame}");
            if frame["type"] == "health" && frame["body"]["correlation_id"] == health_id {
                break;
            }
        }
    })
    .await
    .expect("adapter processed exact event barrier");
    link
}
pub async fn step(
    session: &Session,
    hub: &SecretKey,
    coglet: &str,
    minimum: u64,
    id: u64,
) -> Value {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let status = session
                .request(request(hub, coglet, id, "hub.status", json!({})))
                .await
                .unwrap();
            assert_eq!(status["result"]["state"], "running", "{status}");
            if status["result"]["step"].as_u64().unwrap() >= minimum {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("actual native guest commits")
}
pub async fn tail(
    session: &Session,
    hub: &SecretKey,
    coglet: &str,
    id: u64,
    offset: u64,
) -> (Vec<u8>, u64) {
    let mut req = request(
        hub,
        coglet,
        id,
        "manage.tail_log",
        json!({"from_offset":offset}),
    );
    req["timeout_ms"] = json!(300);
    let result = session.tail_log(req).await.unwrap();
    assert_eq!(result.terminal["type"], "reply", "{}", result.terminal);
    assert!(
        result
            .chunks
            .iter()
            .all(|b| !b.is_empty() && b.len() <= 32768)
    );
    let bytes = result.chunks.concat();
    assert!(bytes.len() <= 65536);
    let next = result.terminal["result"]["next_offset"].as_u64().unwrap();
    assert_eq!(next, offset + bytes.len() as u64);
    (bytes, next)
}
pub fn journal(wal: &Path, wasm: &[u8], seq: u64) -> Value {
    journal_marker(wal, wasm, seq, b"native-tail-guest\n")
}
pub fn journal_marker(wal: &Path, wasm: &[u8], seq: u64, marker: &[u8]) -> Value {
    let store = coglet_runtime::DurableStore::open(wal).unwrap();
    let record = store
        .records()
        .iter()
        .find(|r| {
            r["step"].is_number()
                && r["events"].as_array().is_some_and(|events| {
                    events
                        .iter()
                        .any(|e| e["seq"] == seq && e["kind"] == "speech.start")
                })
        })
        .expect("committed native input event in actual recovered WAL")
        .clone();
    assert_eq!(record["status"], "committed", "{record}");
    assert_eq!(record["engine"]["policy"], coglet_engine_wamr::COMPUTE_MODE);
    assert!(record["usage"]["compute"].as_u64().unwrap() > 0);
    assert_eq!(record["code_hash"], hash(wasm));
    let stdout = hex::decode(record["output_files"]["/logs/stdout"].as_str().unwrap()).unwrap();
    assert!(stdout.ends_with(&[marker, &vec![0; 20000 - marker.len()]].concat()));
    record
}
