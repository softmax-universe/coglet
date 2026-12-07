mod guest;
use anyhow::{Context, bail, ensure};
use coglet_runtime::{NativeEngine, Runtime, RuntimeService};
use serde_json::{Value, json};
use std::{
    fs::OpenOptions,
    io::Write,
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

#[derive(Debug, PartialEq)]
struct Config {
    out: PathBuf,
    warmup: u32,
    steps: u32,
}
impl Config {
    fn parse(args: impl IntoIterator<Item = String>) -> anyhow::Result<Self> {
        let mut args = args.into_iter();
        let (mut out, mut warmup, mut steps, mut rate) = (None, None, None, None);
        while let Some(key) = args.next() {
            let value = args.next().context("each option requires a value")?;
            match key.as_str() {
                "--out" if out.is_none() => out = Some(PathBuf::from(value)),
                "--warmup" if warmup.is_none() => warmup = Some(value.parse::<u32>()?),
                "--steps" if steps.is_none() => steps = Some(value.parse::<u32>()?),
                "--rate-hz" if rate.is_none() => rate = Some(value.parse::<u32>()?),
                _ => bail!("unknown or duplicate option"),
            }
        }
        let config = Self {
            out: out.context("--out is required")?,
            warmup: warmup.unwrap_or(20),
            steps: steps.unwrap_or(100),
        };
        ensure!(
            config.warmup == 20 && config.steps == 100 && rate.unwrap_or(10) == 10,
            "phase 1 requires 20 warmup, 100 measured steps, 10Hz"
        );
        Ok(config)
    }
}
fn git_commit() -> anyhow::Result<String> {
    let result = Command::new("git")
        .args([
            "-C",
            concat!(env!("CARGO_MANIFEST_DIR"), "/../.."),
            "rev-parse",
            "HEAD",
        ])
        .output()?;
    ensure!(result.status.success(), "git provenance unavailable");
    let commit = String::from_utf8(result.stdout)?.trim().to_owned();
    ensure!(hash(&commit, 40), "invalid git provenance");
    // Refuse tracked or untracked changes in the owned producer paths. Other
    // files do not affect this probe; this also permits untracked output files.
    let status = Command::new("git")
        .args([
            "-C",
            concat!(env!("CARGO_MANIFEST_DIR"), "/../.."),
            "status",
            "--porcelain",
            "--",
            "crates/coglet-runtime/examples/step_cost_probe.rs",
            "crates/coglet-runtime/examples/step_cost_support/",
        ])
        .output()?;
    ensure!(
        status.status.success() && status.stdout.is_empty(),
        "commit producer sources before recording samples"
    );
    Ok(commit)
}
fn hash(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn validate(sample: &Value, index: u32) -> anyhow::Result<()> {
    ensure!(sample["schema_version"].as_u64() == Some(1));
    ensure!(sample["sample_index"].as_u64() == Some(index.into()));
    ensure!(sample["warmup"].as_bool() == Some(index < 20));
    ensure!(sample["engine"] == "wamr" && sample["workload"] == "stateful-runtime-v1");
    ensure!(sample["coglets"].as_u64() == Some(1) && sample["rate_hz"].as_u64() == Some(10));
    for (key, length) in [("source_commit", 40), ("state_hash", 64)] {
        ensure!(sample[key].as_str().is_some_and(|s| hash(s, length)));
    }
    for key in ["run_id", "host"] {
        ensure!(sample[key].as_str().is_some_and(|s| !s.is_empty()));
    }
    ensure!(
        sample["step_ns"].as_u64().is_some() && sample["event_to_effect_ns"].as_u64().is_some()
    );
    ensure!(sample["missed_slot"].is_boolean() && sample["outcome"] == "ok");
    ensure!(
        sample["phases_ns"]
            .as_object()
            .is_some_and(|p| p.values().all(|v| v.as_u64().is_some()))
    );
    Ok(())
}
fn nanos(duration: Duration) -> anyhow::Result<u64> {
    Ok(duration.as_nanos().try_into()?)
}

// Fixture-local adapter, invoked only with the runtime's committed action.
// The full ordered action stream is checked again against recovered journals.
#[derive(Default)]
struct RecordingAdapter {
    actions: Vec<Value>,
}
impl RecordingAdapter {
    fn dispatch(&mut self, journal: &Value, index: u32) -> anyhow::Result<()> {
        let actions = journal["actions"].as_array().context("missing effects")?;
        ensure!(
            actions.as_slice() == [guest::action(index)],
            "effect mismatch"
        );
        self.actions.extend(actions.iter().cloned());
        Ok(())
    }
}

pub fn main() -> anyhow::Result<()> {
    let config = Config::parse(std::env::args().skip(1))?;
    // A process-level ceiling also bounds fixture setup, blocking disk I/O and
    // replay, not just the normal sampling loop. A timeout never reports pass.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(120));
        eprintln!("step-cost probe exceeded 120 seconds; output remains partial");
        std::process::exit(124);
    });
    let commit = git_commit()?;
    // Use platform metadata, not hostname/user names or absolute paths.
    let hostname = Command::new("uname").arg("-n").output()?;
    ensure!(hostname.status.success(), "host provenance unavailable");
    let host = format!(
        "{}-{}-{}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        &coglet_runtime::digest(&hostname.stdout)[..16]
    );
    let scratch = tempfile::Builder::new().prefix("step-cost-").tempdir()?;
    let run_id = scratch
        .path()
        .file_name()
        .context("run id")?
        .to_string_lossy()
        .into_owned();
    let wal = scratch.path().join("runtime.wal");
    let (setup, code) = guest::fixture()?;
    let mut engine = NativeEngine::new(
        code.clone(),
        &setup["manifest"]["budgets"],
        8_388_608,
        65_536,
    )
    .map_err(anyhow::Error::msg)?;
    let mut service = RuntimeService::open(&wal, &setup, 4).map_err(anyhow::Error::msg)?;
    let mut adapter = RecordingAdapter::default();
    // Never overwrite an earlier (possibly partial) run.
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&config.out)?;
    let started = Instant::now();
    let deadline = started + Duration::from_secs(120);
    let period = Duration::from_millis(100);
    for index in 0..config.warmup + config.steps {
        let planned = started + period * index;
        if let Some(delay) = planned.checked_duration_since(Instant::now()) {
            std::thread::sleep(delay);
        }
        ensure!(
            Instant::now() < deadline,
            "probe runtime limit exceeded; output remains partial"
        );
        let mut event = setup["inputs"]["events"][0].clone();
        event["seq"] = json!(index + 1);
        event["logical_time"] = json!(u64::from(index + 1) * 100_000);
        let mut context = setup["inputs"].clone();
        context["logical_time"] = event["logical_time"].clone();
        // Start before durable event enqueue AND runtime admission. Planned
        // arrival remains separate, so scheduling delay is never hidden.
        let step_start = Instant::now();
        service.enqueue(event).map_err(anyhow::Error::msg)?;
        let result = service
            .run_next(&context, &mut engine)
            .map_err(anyhow::Error::msg)?
            .context("no step executed")?;
        let journal = &result["journal"];
        ensure!(journal["status"] == "committed", "guest step aborted");
        adapter.dispatch(journal, index + 1)?;
        let end = Instant::now();
        ensure!(
            end < deadline,
            "probe runtime limit exceeded; output remains partial"
        );
        ensure!(
            journal["engine"]["build"] == coglet_engine_wamr::BUILD,
            "not the expected native WAMR build"
        );
        ensure!(
            journal["usage"]["compute"].as_u64().is_some_and(|n| n > 0),
            "no guest execution"
        );
        ensure!(
            journal["output_files"]["/data/count"] == hex::encode((index + 1).to_le_bytes()),
            "guest state mismatch"
        );
        ensure!(
            journal["input_hash"] != journal["output_hash"],
            "state did not change"
        );
        let sample = json!({"schema_version":1,"run_id":run_id,"source_commit":commit,"host":host,
            "engine":"wamr","workload":"stateful-runtime-v1","coglets":1,"rate_hz":10,
            "sample_index":index,"warmup":index < config.warmup,
            "step_ns":nanos(end.duration_since(step_start))?,
            "event_to_effect_ns":nanos(end.duration_since(planned))?,
            "missed_slot":end > planned + period,"state_hash":journal["output_hash"],
            "outcome":"ok","phases_ns":{}});
        validate(&sample, index)?;
        serde_json::to_writer(&mut output, &sample)?;
        writeln!(output)?;
        output.flush()?;
    }
    output.sync_all()?;
    let records = service.records().to_vec();
    drop(service);
    let recovered = RuntimeService::open_completed(&wal, &setup, 4).map_err(anyhow::Error::msg)?;
    ensure!(
        recovered.records() == records && records.len() == 120,
        "durable journal recovery mismatch"
    );
    let recovered_effects: Vec<_> = records
        .iter()
        .flat_map(|r| r["actions"].as_array().unwrap().iter().cloned())
        .collect();
    ensure!(
        recovered_effects == adapter.actions,
        "recorded effects differ from durable effects"
    );
    let mut replay = Runtime::from_fixture(&setup).map_err(anyhow::Error::msg)?;
    let mut replay_engine =
        NativeEngine::new(code, &setup["manifest"]["budgets"], 8_388_608, 65_536)
            .map_err(anyhow::Error::msg)?;
    let hashes = replay
        .replay(&records, &mut replay_engine)
        .map_err(anyhow::Error::msg)?;
    let expected: Vec<_> = records
        .iter()
        .map(|r| r["output_hash"].as_str().unwrap().to_owned())
        .collect();
    ensure!(hashes == expected, "native replay state mismatch");
    ensure!(Instant::now() < deadline, "replay exceeded runtime limit");
    let receipt = json!({"run_id":run_id,"source_commit":commit,"host":host,
        "engine_build":coglet_engine_wamr::BUILD,"committed_steps":records.len(),
        "recorded_effects":adapter.actions.len(),"durable_reopen":true,
        "native_replay_hashes":hashes,"final_state_hash":expected.last(),
        "journal_sha256":coglet_runtime::digest(&coglet_runtime::cbor(&json!(records)).map_err(anyhow::Error::msg)?),
        "samples_sha256":coglet_runtime::digest(&std::fs::read(&config.out)?),
        "internal_phases":"unavailable"});
    let mut receipt_path = config.out.as_os_str().to_os_string();
    receipt_path.push(".custody.json");
    let mut receipt_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(PathBuf::from(receipt_path))?;
    serde_json::to_writer_pretty(&mut receipt_file, &receipt)?;
    receipt_file.sync_all()?;
    eprintln!(
        "WAMR custody verified: 120 committed steps, 120 recorded effects, durable reopen and native replay passed; internal phases unavailable"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }
    #[test]
    fn config_refusal() {
        for s in [
            "",
            "--out x --steps 0",
            "--out x --steps 101",
            "--out x --warmup 0",
            "--out x --rate-hz 1",
            "--out x --rate-hz",
            "--out x --out y",
            "--out x --unknown 1",
            "--out x --steps -1",
        ] {
            assert!(Config::parse(args(s)).is_err(), "{s}");
        }
        assert_eq!(
            Config::parse(args("--out x --warmup 20 --steps 100 --rate-hz 10")).unwrap(),
            Config {
                out: "x".into(),
                warmup: 20,
                steps: 100
            }
        );
    }
    #[test]
    fn deterministic_sample_validation() {
        let sample = json!({"schema_version":1,"run_id":"test","source_commit":"a".repeat(40),"host":"fixture","engine":"wamr","workload":"stateful-runtime-v1","coglets":1,"rate_hz":10,"sample_index":20,"warmup":false,"step_ns":123,"event_to_effect_ns":456,"missed_slot":false,"state_hash":"b".repeat(64),"outcome":"ok","phases_ns":{}});
        validate(&sample, 20).unwrap();
        for (key, value) in [
            ("step_ns", json!(-1)),
            ("step_ns", json!(true)),
            ("sample_index", json!(21)),
            ("warmup", json!(true)),
            ("state_hash", json!("x".repeat(64))),
            ("phases_ns", json!({"fake":-1})),
            ("source_commit", json!("A".repeat(40))),
            ("engine", json!("mock")),
        ] {
            let mut bad = sample.clone();
            bad[key] = value;
            assert!(validate(&bad, 20).is_err(), "{key}");
        }
    }
    #[test]
    fn recording_adapter_refuses_wrong_effect() {
        assert!(
            RecordingAdapter::default()
                .dispatch(&json!({"actions":[guest::action(2)]}), 1)
                .is_err()
        );
    }
}
