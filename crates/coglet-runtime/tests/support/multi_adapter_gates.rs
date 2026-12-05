use super::*;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
};

pub fn action_catalog() -> Value {
    json!([{"name":"speech.control","events":["speech.start"],"reads":[],
        "actions":["speech.speak_chunk"],"exclusive":["audio.mic","audio.speaker"],
        "schemas":{"speech.start":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-start",
        "speech.speak_chunk":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speak-chunk"}}])
}

pub fn action_files(coglet: &str) -> BTreeMap<String, String> {
    let mut files = files_with_marker(coglet, "native-tail-guest");
    let wasm = wat::parse_str(action_wat(coglet)).unwrap();
    let mut provenance =
        wire::decode(&hex::decode(&files["build/provenance.cbor"]).unwrap()).unwrap();
    provenance["original_sha256"] = json!(hash(&wasm));
    provenance["rewritten_sha256"] = json!(hash(&wasm));
    files.insert("bin/step.wasm".into(), hex::encode(wasm));
    files.insert(
        "build/provenance.cbor".into(),
        hex::encode(wire::encode(&provenance).unwrap()),
    );
    let mut manifest: Value =
        serde_json::from_slice(&hex::decode(&files["manifest.json"]).unwrap()).unwrap();
    manifest["required_capabilities"] = json!(["speech.start", "speech.speak_chunk"]);
    files.insert(
        "manifest.json".into(),
        hex::encode(serde_json::to_vec(&manifest).unwrap()),
    );
    files
}

pub async fn enable(socket: &Path, actor: &str, coglet: &str, i: usize, pins: &Value) -> Value {
    lease(socket, actor, coglet, i, pins, true).await
}
pub async fn refused_enable(
    socket: &Path,
    actor: &str,
    coglet: &str,
    i: usize,
    pins: &Value,
) -> Value {
    lease(socket, actor, coglet, i, pins, false).await
}
async fn lease(
    socket: &Path,
    actor: &str,
    coglet: &str,
    i: usize,
    pins: &Value,
    expected: bool,
) -> Value {
    let call = async |method: &str, params: Value| {
        let mut link = UnixStream::connect(socket).await.unwrap();
        let frame = json!({"version":1,"method":method,"nonce":format!("{method}-{i}"),
            "principal":format!("p{i}"),"actor":actor,"target":coglet,"ticket":null,"params":params});
        let mut bytes = serde_json::to_vec(&frame).unwrap();
        bytes.push(b'\n');
        link.write_all(&bytes).await.unwrap();
        let mut line = String::new();
        tokio::time::timeout(
            Duration::from_secs(8),
            BufReader::new(link).read_line(&mut line),
        )
        .await
        .unwrap()
        .unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        if reply["ok"] == true {
            assert_eq!(reply["target"], coglet);
        }
        reply
    };
    let attested = call("attest_applied", pins.clone()).await;
    assert_eq!(attested["ok"], true, "{attested}");
    let mut params = pins.clone();
    params["daemon_instance"] = attested["daemon_instance"].clone();
    let enabled = call("enable_output_lease", params).await;
    assert_eq!(enabled["ok"], expected, "{enabled}");
    if expected {
        assert_eq!(enabled["daemon_instance"], attested["daemon_instance"]);
    } else {
        assert_eq!(
            enabled["error"]["code"], "conflict",
            "original stop obligation remains retained: {enabled}"
        );
    }
    attested["daemon_instance"].clone()
}

pub async fn closed(path: &Path, surface: &str) {
    let mut link = UnixStream::connect(path).await.unwrap();
    send(&mut link,"hello",json!({"surface":surface,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"a".repeat(32)})).await;
    let mut byte = [0];
    let n = tokio::time::timeout(Duration::from_secs(3), link.read(&mut byte))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n, 0, "other target's lease cannot publish even hello bytes");
}

pub fn action_journal(wal: &Path, wasm: &[u8], coglet: &str, seq: u64) -> Value {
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
        .unwrap()
        .clone();
    assert_eq!(record["status"], "committed");
    assert_eq!(record["engine"]["policy"], coglet_engine_wamr::COMPUTE_MODE);
    assert!(record["usage"]["compute"].as_u64().unwrap() > 0);
    assert_eq!(record["code_hash"], hash(wasm));
    let emit = record["calls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["op"] == "emit")
        .unwrap();
    assert_eq!(emit["argument"]["coglet"], coglet);
    assert_eq!(emit["result"], 0);
    record
}

fn action_wat(coglet: &str) -> String {
    let id = "0".repeat(32);
    let action = json!({"coglet":coglet,"id":id,"capability":"speech.speak_chunk",
        "args":{"stream":"a".repeat(32),"chunk":0,"text":"proposal","final":true},
        "deadline":50_000_000u64,"correlation_id":"5".repeat(32)});
    let raw = coglet_runtime::cbor(&action).unwrap();
    let offset = raw
        .windows(32)
        .position(|window| window == id.as_bytes())
        .unwrap();
    let data: String = raw.iter().map(|byte| format!("\\{byte:02x}")).collect();
    format!(
        "(module (import \"coglet_v0\" \"emit\" (func $emit (param i32 i32) (result i32)))
        (memory (export \"memory\") 1 2) (data (i32.const 0) \"{data}\")
        (func (export \"abi_alloc\") (param i32) (result i32) i32.const 8192)
        (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32)
          (local $i i32) (local $n i32)
          (loop $digits
            local.get 2 local.get $i i32.const 2 i32.shl i64.extend_i32_u i64.shr_u i32.wrap_i64
            i32.const 15 i32.and local.set $n
            i32.const {offset} local.get $i i32.add
            local.get $n i32.const 48 i32.add
            local.get $n i32.const 9 i32.gt_u i32.const 39 i32.mul i32.add
            i32.store8
            local.get $i i32.const 1 i32.add local.tee $i i32.const 4 i32.lt_u br_if $digits)
          i32.const 0 i32.const {len} call $emit drop i32.const 0))",
        len = raw.len()
    )
}

async fn send(link: &mut UnixStream, kind: &str, body: Value) {
    let raw = coglet_runtime::cbor(&json!({"type":kind,"body":body})).unwrap();
    link.write_u32(raw.len() as u32).await.unwrap();
    link.write_all(&raw).await.unwrap();
}
pub async fn action_event(
    path: &Path,
    surface: &str,
    coglet: &str,
    epoch: u64,
    seq: u64,
) -> (UnixStream, Value) {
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
        json!({"revision":1,"clock":1100,"entries":action_catalog(),"correlation_id":"b".repeat(32)}),
    )
    .await;
    send(&mut link,"grants",json!({"epoch":epoch,"entries":[{"coglet":coglet,"operations":["speech.start","speech.speak_chunk"],"resources":["audio.mic","audio.speaker"],"expires":100_000_000}],"correlation_id":"c".repeat(32)})).await;
    send(&mut link,"event",json!({"source":surface,"seq":seq,"logical_time":2000+seq,"kind":"speech.start","payload":{"utterance":correlation(seq),"position_ms":0},"correlation_id":correlation(seq)})).await;
    let health_id = correlation(0x1000 + seq);
    send(
        &mut link,
        "health",
        json!({"state":"ready","clock":3000+seq,"pending":0,"correlation_id":health_id}),
    )
    .await;
    let mut act = None;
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
            if frame["type"] == "act" {
                act = Some(frame.clone());
            }
            if frame["type"] == "health" && frame["body"]["correlation_id"] == health_id {
                break;
            }
        }
    })
    .await
    .expect("adapter processed exact event barrier");
    let act = act.expect("actual Wasm act before exact health barrier");
    assert_eq!(act["body"]["action"]["coglet"], coglet);
    (link, act)
}
