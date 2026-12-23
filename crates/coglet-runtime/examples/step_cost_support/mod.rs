use anyhow::{Result, ensure};
use coglet_runtime::{
    NativeEngine, Runtime, RuntimeService, SurfaceBinding, SurfaceSession, cbor, digest,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::OpenOptions,
    io::Write,
    path::PathBuf,
    process::Command,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const TOTAL: usize = 120;
const PERIOD: Duration = Duration::from_millis(100);
const OWNER: &str = "coglet:1111111111111111111111111111111111111111111111111111111111111111";
const SURFACE: &str = "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

#[derive(Debug, PartialEq)]
struct Config {
    out: PathBuf,
}
impl Config {
    fn parse(args: impl IntoIterator<Item = String>) -> Result<Self> {
        let mut args = args.into_iter();
        let mut values = BTreeMap::new();
        while let Some(key) = args.next() {
            ensure!(
                ["--out", "--warmup", "--steps", "--rate-hz"].contains(&key.as_str()),
                "unknown option"
            );
            let value = args
                .next()
                .ok_or_else(|| anyhow::anyhow!("missing option value"))?;
            ensure!(values.insert(key, value).is_none(), "duplicate option");
        }
        for (key, expected) in [("--warmup", "20"), ("--steps", "100"), ("--rate-hz", "10")] {
            ensure!(
                values.get(key).is_none_or(|v| v == expected),
                "phase 1 requires {key} {expected}"
            );
        }
        let out = PathBuf::from(
            values
                .get("--out")
                .ok_or_else(|| anyhow::anyhow!("--out required"))?,
        );
        ensure!(!out.as_os_str().is_empty(), "empty output path");
        Ok(Self { out })
    }
}

fn action(index: usize) -> Value {
    json!({"coglet":OWNER,"id":format!("{:032x}", index + 1),"capability":"expression.set_expression",
        "args":{"expression":"happy","intensity":500,"duration_ms":10},"deadline":30_000_000,
        "correlation_id":"44444444444444444444444444444444"})
}

pub(crate) fn escaped(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("\\{b:02x}")).collect()
}

// A fresh-instance guest: the counter is loaded from /data, never retained in memory.
// Every WASI/emit return and byte count is checked; a failed read/write traps.
fn guest() -> Result<Vec<u8>> {
    let mut data = String::new();
    for i in 0..TOTAL {
        let raw = cbor(&action(i)).map_err(anyhow::Error::msg)?;
        ensure!(raw.len() < 508, "action exceeds slot");
        let mut slot = (raw.len() as u32).to_le_bytes().to_vec();
        slot.extend(raw);
        data.push_str(&format!(
            "(data (i32.const {}) \"{}\")",
            2048 + i * 512,
            escaped(&slot)
        ));
    }
    Ok(wat::parse_str(format!(
        r#"(module
      (import "wasi_snapshot_preview1" "path_open" (func $open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "fd_read" (func $read (param i32 i32 i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "fd_write" (func $write (param i32 i32 i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "fd_close" (func $close (param i32) (result i32)))
      (import "coglet_v0" "emit" (func $emit (param i32 i32) (result i32)))
      (memory (export "memory") 2 2)
      (data (i32.const 0) "count") {data}
      (func $check (param $errno i32) local.get $errno if unreachable end)
      (func (export "abi_alloc") (param i32) (result i32) i32.const 65536)
      (func (export "handle") (param i32 i32 i64 i64 i64) (result i32) (local $slot i32)
        i32.const 4 i32.const 0 i32.const 0 i32.const 5 i32.const 0
        i64.const 2 i64.const 0 i32.const 0 i32.const 80 call $open call $check
        i32.const 64 i32.const 128 i32.store
        i32.const 68 i32.const 4 i32.store
        i32.const 80 i32.load i32.const 64 i32.const 1 i32.const 84 call $read call $check
        i32.const 84 i32.load i32.const 4 i32.ne if unreachable end
        i32.const 80 i32.load call $close call $check
        i32.const 128 i32.load i32.const 120 i32.ge_u if unreachable end
        i32.const 128 i32.load i32.const 512 i32.mul i32.const 2048 i32.add local.set $slot
        i32.const 128 i32.const 128 i32.load i32.const 1 i32.add i32.store
        i32.const 4 i32.const 0 i32.const 0 i32.const 5 i32.const 8
        i64.const 64 i64.const 0 i32.const 0 i32.const 80 call $open call $check
        i32.const 80 i32.load i32.const 64 i32.const 1 i32.const 84 call $write call $check
        i32.const 84 i32.load i32.const 4 i32.ne if unreachable end
        i32.const 80 i32.load call $close call $check
        local.get $slot i32.const 4 i32.add local.get $slot i32.load call $emit call $check
        i32.const 0))"#
    ))?)
}

pub(crate) fn setup(wasm: &[u8]) -> Result<Value> {
    // Retained public conformance setup, not a mock execution or publication claim.
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json"))?;
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup.as_object_mut().unwrap().remove("guest_script");
    setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(wasm));
    setup["initial_files"]["/data/count"] = json!("00000000");
    let raw = hex::decode(
        setup["initial_files"]["/code/build/provenance.cbor"]
            .as_str()
            .unwrap(),
    )?;
    let mut provenance: Value = coglet_types::decode_profile(&raw)
        .map_err(anyhow::Error::msg)?
        .deserialized()
        .map_err(anyhow::Error::msg)?;
    provenance["rewritten_sha256"] = json!(digest(wasm));
    setup["initial_files"]["/code/build/provenance.cbor"] =
        json!(hex::encode(cbor(&provenance).map_err(anyhow::Error::msg)?));
    setup["manifest"]["id"] = json!(OWNER);
    setup["manifest"]["budgets"] = json!({"compute":1_000_000,"compute_mode":coglet_engine_wamr::COMPUTE_MODE,
        "memory_pages":2,"wall_time_us":500_000,"max_events":1,"host_bytes":1_000_000});
    setup["manifest"]["subscriptions"] = json!(["sensor.tick"]);
    setup["manifest"]["required_capabilities"] = json!(["expression.set_expression"]);
    setup["manifest"]["exclusive_outputs"] = json!(["display.face"]);
    setup["initial_effect_ids"] = json!({"actions":[],"timers":[],"llm_requests":[]});
    for key in [
        "initial_actions",
        "initial_timers",
        "initial_llm_requests",
        "initial_inbox_wakes",
    ] {
        setup[key] = json!([]);
    }
    Ok(setup)
}

fn adapter() -> Result<SurfaceSession> {
    let mut session = SurfaceSession::new(
        SurfaceBinding::new(SURFACE.into(), vec![OWNER.into()]).map_err(anyhow::Error::msg)?,
    );
    for (kind, body) in [
        (
            "hello",
            json!({"surface":SURFACE,"offer":{"versions":["0.1"]},"clock":0,"correlation_id":"1".repeat(32)}),
        ),
        (
            "capabilities",
            json!({"revision":1,"clock":0,"entries":[{"name":"expression.control","events":[],"reads":[],"actions":["expression.set_expression"],"exclusive":["display.face"],"schemas":{"expression.set_expression":"https://coglet.dev/spec/messages/expression.schema.json#/$defs/set-expression"}}],"correlation_id":"2".repeat(32)}),
        ),
        (
            "grants",
            json!({"epoch":1,"entries":[{"coglet":OWNER,"operations":["expression.set_expression"],"resources":["display.face"],"expires":120_000_001}],"correlation_id":"3".repeat(32)}),
        ),
    ] {
        ensure!(
            session.send(
                &cbor(&json!({"type":kind,"body":body})).map_err(anyhow::Error::msg)?,
                0
            ) == 0,
            "fixture adapter handshake refused"
        );
    }
    Ok(session)
}

pub(crate) fn native(wasm: &[u8], setup: &Value) -> Result<NativeEngine> {
    NativeEngine::new(
        wasm.to_vec(),
        &setup["manifest"]["budgets"],
        8_388_608,
        65_536,
    )
    .map_err(anyhow::Error::msg)
}

fn validate_record(record: &Value, index: usize) -> Result<()> {
    ensure!(record["status"] == "committed", "guest did not commit");
    ensure!(
        record["step"] == index && record["engine"]["build"] == coglet_engine_wamr::BUILD,
        "wrong native step"
    );
    ensure!(
        record["usage"]["compute"].as_u64().is_some_and(|v| v > 0),
        "missing native compute"
    );
    ensure!(
        record["actions"] == json!([action(index)]),
        "effect differs"
    );
    ensure!(
        record["output_files"]["/data/count"] == hex::encode(((index + 1) as u32).to_le_bytes()),
        "guest state differs"
    );
    let hash = record["output_hash"].as_str().unwrap_or_default();
    ensure!(is_hex(hash, 64), "missing state hash");
    Ok(())
}

pub(crate) fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn ns(duration: Duration) -> Result<u64> {
    Ok(u64::try_from(duration.as_nanos())?)
}

fn sample(
    run_id: &str,
    commit: &str,
    host: &str,
    index: usize,
    step_ns: u64,
    event_ns: u64,
    hash: &str,
) -> Result<Value> {
    ensure!(
        is_hex(commit, 40) && is_hex(hash, 64),
        "invalid sample provenance/hash"
    );
    ensure!(
        !run_id.is_empty() && !host.is_empty() && index < TOTAL && event_ns >= step_ns,
        "invalid sample observation"
    );
    Ok(
        json!({"schema_version":1,"run_id":run_id,"source_commit":commit,"host":host,
        "engine":"wamr","workload":"stateful-runtime-v1","coglets":1,"rate_hz":10,
        "sample_index":index,"warmup":index < 20,"step_ns":step_ns,"event_to_effect_ns":event_ns,
        "missed_slot":event_ns > ns(PERIOD)?,"state_hash":hash,"outcome":"ok","phases_ns":{}}),
    )
}

pub fn run() -> Result<()> {
    let config = Config::parse(std::env::args().skip(1))?;
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(repo)
        .output()?;
    ensure!(output.status.success(), "git provenance unavailable");
    let commit = String::from_utf8(output.stdout)?.trim().to_owned();
    ensure!(is_hex(&commit, 40), "invalid source commit");
    let host_output = Command::new("hostname").output()?;
    ensure!(host_output.status.success(), "host provenance unavailable");
    let host = String::from_utf8(host_output.stdout)?.trim().to_owned();
    ensure!(!host.is_empty() && !host.contains('/'), "invalid host");
    let run_id = format!(
        "{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    );
    let wasm = guest()?;
    let setup = setup(&wasm)?;
    let scratch = tempfile::Builder::new().prefix("step-cost-").tempdir()?;
    let wal = scratch.path().join("state.wal");
    let mut service = RuntimeService::open(&wal, &setup, 8).map_err(anyhow::Error::msg)?;
    let mut engine = native(&wasm, &setup)?;
    let mut adapter = adapter()?;
    // Exclusive creation: never truncate user data, and flush each complete sample.
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&config.out)?;
    let mut effects = Vec::new();
    let origin = Instant::now();
    for index in 0..TOTAL {
        let planned = origin + PERIOD * index as u32;
        std::thread::sleep(planned.saturating_duration_since(Instant::now()));
        let logical_time = index as u64 * 100_000;
        // Keep the fixture-local link live through the 12-second schedule.
        // This uses the ordinary protocol heartbeat, not a timeout bypass.
        ensure!(
            adapter.send(
                &cbor(
                    &json!({"type":"health","body":{"state":"ready","clock":logical_time,
                    "pending":0,"correlation_id":"6".repeat(32)}})
                )
                .map_err(anyhow::Error::msg)?,
                logical_time,
            ) == 0,
            "fixture adapter heartbeat refused"
        );
        let context = json!({"trace_id":"55555555555555555555555555555555","seed":7,
            "logical_time":logical_time,"budgets":setup["manifest"]["budgets"],
            "grants":["expression.set_expression"],"boundary":[]});
        let event = json!({"source":OWNER,"kind":"sensor.tick","seq":index,"logical_time":logical_time,
            "payload":{},"correlation_id":"44444444444444444444444444444444"});
        // Includes router admission + durable enqueue, fresh native instance,
        // /data I/O, tree hash, WAL commit and dispatch to this local recorder.
        let started = Instant::now();
        service.enqueue(event).map_err(anyhow::Error::msg)?;
        let result = service
            .run_next(&context, &mut engine)
            .map_err(anyhow::Error::msg)?
            .ok_or_else(|| anyhow::anyhow!("missing step"))?;
        let record = &result["journal"];
        validate_record(record, index)?;
        let bytes = service
            .prepare_dispatch(
                &adapter,
                action(index)["id"].as_str().unwrap(),
                logical_time,
            )
            .map_err(anyhow::Error::msg)?;
        let envelope: Value = coglet_types::decode("surface-message", &bytes)
            .map_err(anyhow::Error::msg)?
            .deserialized()
            .map_err(anyhow::Error::msg)?;
        ensure!(
            envelope["type"] == "act" && envelope["body"]["action"]["id"] == action(index)["id"],
            "adapter received wrong effect"
        );
        // Deadlines are translated by the public dispatch API. All other effect
        // bytes must equal the deterministic guest's intent.
        let mut observed = envelope["body"]["action"].clone();
        observed["deadline"] = action(index)["deadline"].clone();
        ensure!(observed == action(index), "adapter effect differs");
        effects.push(observed);
        let completed = Instant::now();
        let observation = sample(
            &run_id,
            &commit,
            &host,
            index,
            ns(completed.duration_since(started))?,
            ns(completed.duration_since(planned))?,
            record["output_hash"].as_str().unwrap(),
        )?;
        serde_json::to_writer(&mut out, &observation)?;
        out.write_all(b"\n")?;
        out.flush()?;
    }
    let records = service.records().to_vec();
    ensure!(
        records.len() == TOTAL && effects.len() == TOTAL,
        "partial run"
    );
    drop(service);
    let reopened = RuntimeService::open(&wal, &setup, 8).map_err(anyhow::Error::msg)?;
    ensure!(
        reopened.records() == records,
        "durable journal differs on reopen"
    );
    drop(reopened);
    let expected: Vec<String> = records
        .iter()
        .enumerate()
        .map(|(i, r)| {
            validate_record(r, i)?;
            Ok(r["output_hash"].as_str().unwrap().to_owned())
        })
        .collect::<Result<_>>()?;
    let actual = Runtime::from_fixture(&setup)
        .map_err(anyhow::Error::msg)?
        .replay(&records, &mut native(&wasm, &setup)?)
        .map_err(anyhow::Error::msg)?;
    ensure!(
        actual == expected,
        "native journal/state/effect replay differs"
    );
    out.sync_all()?;
    eprintln!(
        "step_cost_probe: 20 warmup + 100 measured; 120 effects checked; durable reopen and fresh WAMR replay passed; internal phases unavailable"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(args: &[&str]) -> Result<Config> {
        Config::parse(args.iter().map(|s| s.to_string()))
    }
    #[test]
    fn config_refuses_non_phase_one_and_ambiguous_options() {
        for args in [
            vec![],
            vec!["--out", ""],
            vec!["--out"],
            vec!["--out", "x", "--steps", "0"],
            vec!["--out", "x", "--steps", "101"],
            vec!["--out", "x", "--warmup", "0"],
            vec!["--out", "x", "--rate-hz", "60"],
            vec!["--out", "x", "--coglets", "100"],
            vec!["--out", "x", "--out", "y"],
        ] {
            assert!(parse(&args).is_err(), "{args:?}");
        }
        assert_eq!(
            parse(&[
                "--out",
                "x",
                "--warmup",
                "20",
                "--steps",
                "100",
                "--rate-hz",
                "10"
            ])
            .unwrap()
            .out,
            PathBuf::from("x")
        );
    }
    #[test]
    fn deterministic_sample_validation_preserves_observations() {
        let commit = "a".repeat(40);
        let hash = "b".repeat(64);
        let a = sample("run", &commit, "host", 19, 12, 34, &hash).unwrap();
        assert_eq!(a["step_ns"], 12);
        assert_eq!(a["event_to_effect_ns"], 34);
        assert_eq!(a["warmup"], true);
        assert_eq!(a["phases_ns"], json!({}));
        let b = sample("run", &commit, "host", 20, 0, 100_000_001, &hash).unwrap();
        assert_eq!(b["warmup"], false);
        assert_eq!(b["missed_slot"], true);
        assert!(sample("run", &commit, "host", 120, 0, 0, &hash).is_err());
        assert!(sample("run", &commit, "host", 0, 2, 1, &hash).is_err());
        assert!(sample("run", "unknown", "host", 0, 0, 0, &hash).is_err());
        assert!(sample("run", &commit, "host", 0, 0, 0, "missing").is_err());
        assert_eq!(
            serde_json::from_str::<Value>(&serde_json::to_string(&a).unwrap()).unwrap(),
            a
        );
    }
    #[test]
    fn deterministic_record_validation_rejects_missing_or_wrong_results() {
        let record = json!({"status":"committed","step":0,"engine":{"build":coglet_engine_wamr::BUILD},"usage":{"compute":1},"actions":[action(0)],"output_files":{"/data/count":"01000000"},"output_hash":"b".repeat(64)});
        validate_record(&record, 0).unwrap();
        for key in [
            "status",
            "step",
            "engine",
            "usage",
            "actions",
            "output_files",
            "output_hash",
        ] {
            let mut broken = record.clone();
            broken.as_object_mut().unwrap().remove(key);
            assert!(validate_record(&broken, 0).is_err(), "{key}");
        }
    }
}
