//! Offline recording inspector; never dispatches recorded proposals.
use coglet_fast_loop::decision_stream::{Config, DecisionModelCoglet, Input, State};
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::{Read, Write},
};

const MAX_INPUT: usize = 1024 * 1024;
const MAX_OUTPUT: usize = 4 * 1024 * 1024;
const MAX_STATE: usize = 256 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recording {
    config: RecordedConfig,
    seed: u64,
    batches: Vec<Batch>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordedConfig {
    coglet: String,
    control_source: String,
    observation_source: String,
    backend_source: String,
    state_path: String,
    action_timeout_us: u64,
    allowed_inputs: BTreeSet<Input>,
    memory_every: u32,
}
impl RecordedConfig {
    fn into_config(self) -> Result<Config, &'static str> {
        if self.action_timeout_us == 0
            || self.allowed_inputs.len() > 32
            || self
                .allowed_inputs
                .iter()
                .any(|i| i.name.is_empty() || i.name.len() > 128)
            || [
                &self.coglet,
                &self.control_source,
                &self.observation_source,
                &self.backend_source,
                &self.state_path,
            ]
            .iter()
            .any(|s| s.is_empty() || s.len() > 256)
        {
            return Err("invalid config");
        }
        Ok(Config {
            coglet: self.coglet,
            control_source: self.control_source,
            observation_source: self.observation_source,
            backend_source: self.backend_source,
            state_path: self.state_path,
            action_timeout_us: self.action_timeout_us,
            allowed_inputs: self.allowed_inputs,
            memory_every: self.memory_every,
        })
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    step: u64,
    logical_time: u64,
    events: Vec<Event>,
    // Explicit recording of an emit refusal, not a grant or host policy change.
    refuse_emit: Option<String>,
}
#[derive(Clone, Default)]
struct RecordingHost {
    state_path: String,
    state: Option<Vec<u8>>,
    proposed: Vec<Value>,
    refuse: Option<String>,
    now: u64,
}
impl Host for RecordingHost {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        if op != Operation::Emit || self.proposed.len() >= 128 || bytes.len() > MAX_STATE {
            return 3;
        }
        let Ok(action) = coglet_types::decode_typed::<Value>("common::action", bytes) else {
            return 3;
        };
        if !action["deadline"].as_u64().is_some_and(|d| d > self.now) {
            return 3;
        }
        let refused = self.refuse.as_deref() == action["capability"].as_str();
        self.proposed.push(action);
        if refused { 2 } else { 0 }
    }
    fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
        if path != self.state_path {
            return Err(HostError::InvalidArgument);
        }
        Ok(self.state.clone())
    }
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        if path != self.state_path || bytes.len() > MAX_STATE {
            return Err(HostError::ResourceExhausted);
        }
        self.state = Some(bytes.to_vec());
        Ok(())
    }
}
#[derive(Serialize)]
struct StepReport {
    step: u64,
    outcome: &'static str,
    state_digest: String,
    action_digest: String,
    proposed_action_digest: String,
    proposed_actions: Vec<Value>,
    committed_actions: Vec<Value>,
    dropped_observations: u64,
    held_inputs: BTreeSet<Input>,
}
#[derive(Serialize)]
struct Report {
    steps: Vec<StepReport>,
    final_held_inputs: BTreeSet<Input>,
}
fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn encoded<T: Serialize>(value: &T) -> Result<Vec<u8>, &'static str> {
    serde_json::to_vec(value).map_err(|_| "encoding failed")
}
// Scan before recursive JSON deserialization: escaped quotes/braces in strings
// do not count. Syntax validation remains serde's responsibility.
fn check_depth(bytes: &[u8]) -> Result<(), &'static str> {
    let (mut depth, mut quoted, mut escaped) = (0usize, false, false);
    for &b in bytes {
        if quoted {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                quoted = false;
            }
        } else {
            match b {
                b'"' => quoted = true,
                b'{' | b'[' => {
                    depth += 1;
                    if depth > 32 {
                        return Err("nesting limit");
                    }
                }
                b'}' | b']' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    Ok(())
}
fn check_value(value: &Value, nodes: &mut usize) -> Result<(), &'static str> {
    *nodes += 1;
    if *nodes > 32768 {
        return Err("record limit");
    }
    match value {
        Value::String(s) if s.len() > 4096 => return Err("text limit"),
        Value::Array(a) => {
            for v in a {
                check_value(v, nodes)?;
            }
        }
        Value::Object(m) => {
            for (k, v) in m {
                if k.len() > 256 {
                    return Err("key limit");
                }
                check_value(v, nodes)?;
            }
        }
        _ => {}
    }
    Ok(())
}
fn replay(bytes: &[u8]) -> Result<Vec<u8>, &'static str> {
    check_depth(bytes)?;
    let value: Value = serde_json::from_slice(bytes).map_err(|_| "invalid recording")?;
    check_value(&value, &mut 0)?;
    let recording: Recording = serde_json::from_value(value).map_err(|_| "invalid recording")?;
    if recording.batches.is_empty() || recording.batches.len() > 128 {
        return Err("batch limit");
    }
    let mut count = 0;
    let mut previous = None;
    for b in &recording.batches {
        count += b.events.len();
        if b.events.len() > 64
            || count > 1024
            || previous.is_some_and(|(s, t)| b.step <= s || b.logical_time < t)
            || b.refuse_emit
                .as_ref()
                .is_some_and(|s| s.is_empty() || s.len() > 128)
        {
            return Err("invalid batch");
        }
        previous = Some((b.step, b.logical_time));
    }
    let coglet = DecisionModelCoglet {
        config: recording.config.into_config()?,
    };
    let mut host = RecordingHost {
        state_path: coglet.config.state_path.clone(),
        ..Default::default()
    };
    let mut steps = Vec::new();
    let mut output_bytes = 0;
    for batch in recording.batches {
        let mut overlay = host.clone();
        overlay.proposed.clear();
        overlay.refuse = batch.refuse_emit;
        overlay.now = batch.logical_time;
        let result = coglet.wake(
            &mut Context::new(&mut overlay, batch.step, batch.logical_time, recording.seed),
            &batch.events,
        );
        let proposed_actions = std::mem::take(&mut overlay.proposed);
        let (outcome, committed_actions) = match result {
            Ok(()) => {
                host = overlay;
                ("committed", proposed_actions.clone())
            }
            Err(HostError::PermissionDenied) if overlay.refuse.is_some() => ("rolled_back", vec![]),
            Err(_) => return Err("wake failed"),
        };
        let state = match &host.state {
            Some(bytes) => serde_json::from_slice::<State>(bytes).map_err(|_| "invalid state")?,
            None => State::default(),
        };
        let report = StepReport {
            step: batch.step,
            outcome,
            state_digest: digest(&encoded(&state)?),
            action_digest: digest(&encoded(&committed_actions)?),
            proposed_action_digest: digest(&encoded(&proposed_actions)?),
            proposed_actions,
            committed_actions,
            dropped_observations: state.dropped_frames,
            held_inputs: state.held,
        };
        output_bytes += encoded(&report)?.len();
        if output_bytes > MAX_OUTPUT - 16384 {
            return Err("output limit");
        }
        steps.push(report);
    }
    let final_held_inputs = steps.last().ok_or("batch limit")?.held_inputs.clone();
    let mut output = encoded(&Report {
        steps,
        final_held_inputs,
    })?;
    if output.len() >= MAX_OUTPUT {
        return Err("output limit");
    }
    output.push(b'\n');
    Ok(output)
}
fn run() -> Result<(), &'static str> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or("expected one recording path")?;
    if args.next().is_some() {
        return Err("expected one recording path");
    }
    let file = std::fs::File::open(path).map_err(|_| "cannot open recording")?;
    if !file
        .metadata()
        .map_err(|_| "cannot inspect recording")?
        .is_file()
    {
        return Err("expected regular recording file");
    }
    let mut bytes = Vec::new();
    file.take((MAX_INPUT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read recording")?;
    if bytes.len() > MAX_INPUT {
        return Err("input limit");
    }
    // Buffer all output: even a malformed final wake publishes no partial report.
    let output = replay(&bytes)?;
    std::io::stdout()
        .lock()
        .write_all(&output)
        .map_err(|_| "cannot write report")
}
fn main() {
    if let Err(error) = run() {
        eprintln!("decision_replay: {error}");
        std::process::exit(1);
    }
}
