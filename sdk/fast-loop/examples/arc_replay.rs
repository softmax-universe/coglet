//! Offline recorded replay: cargo run --locked -p coglet-fast-loop --example
//! arc_replay -- sdk/fast-loop/tests/fixtures/arc_replay.json
//!
//! One JSON document (file or `-` for stdin), at most 1 MiB, 64 kit verbs and
//! 256 inputs. Plans use the existing Arc text/JSON grammar; arrival sources are
//! parsed against the same kit. No Host, provider, product kernels, or actions
//! are executed. Act/Cancel are descriptions only. Invalid input, parse errors,
//! exhausted fuel, and output overflow produce stderr + exit 2, with no stdout.
//!
//! `threshold` is integer thousandths (0..=1000). Each input contains a recorded
//! `world` and a tagged `input`: Tick, Outcome {id,result:{Ok:value}|{Err:string}},
//! Arrive {source}, or Stop. `fuel` is a shared replay budget (1..=10,000,000).
//! Output preserves an effects row per input, final status and a SHA-256 digest
//! of compact serde JSON {effects,machine}; this is a replay fingerprint, not an
//! authentication claim or a protocol/state-hash change.
use coglet_fast_loop::{
    Budget,
    arc::{ArgType, Effect, Input, Kit, Machine, Program, Verb},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read, Write},
};

const MAX_INPUT: usize = 1024 * 1024;
const MAX_OUTPUT: usize = 4 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Replay {
    kit: BTreeMap<String, VerbSpec>,
    source: String,
    threshold: u16,
    fuel: u64,
    inputs: Vec<Recorded>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VerbSpec {
    impact: u16,
    args: BTreeMap<String, ArgType>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recorded {
    world: Value,
    input: RecordedInput,
}
#[derive(Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
enum RecordedInput {
    Tick,
    Outcome {
        id: u64,
        result: Result<Value, String>,
    },
    Arrive {
        source: String,
    },
    Stop,
}

// Validate even values on Stop/ignored outcomes: Machine deliberately bypasses
// its meter for Stop, but the offline file still has a bounded integer profile.
fn value_profile(v: &Value, depth: usize) -> bool {
    depth <= 64
        && match v {
            Value::Number(n) => n.is_i64() || n.is_u64(),
            Value::Array(a) => a.iter().all(|v| value_profile(v, depth + 1)),
            Value::Object(m) => m.values().all(|v| value_profile(v, depth + 1)),
            _ => true,
        }
}

// A serialization sink that refuses before growing past the output limit.
struct BoundedBytes(Vec<u8>);
impl Write for BoundedBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_OUTPUT.saturating_sub(self.0.len()) {
            return Err(io::Error::other("output byte limit"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn encode(value: &impl Serialize) -> Result<Vec<u8>, String> {
    let mut out = BoundedBytes(Vec::new());
    serde_json::to_writer(&mut out, value).map_err(|e| e.to_string())?;
    Ok(out.0)
}
fn replay(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let value: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    if !value_profile(&value, 0) {
        return Err("integer/depth limit".into());
    }
    let recorded: Replay = serde_json::from_value(value).map_err(|e| e.to_string())?;
    if recorded.kit.len() > 64
        || recorded.inputs.len() > 256
        || recorded.threshold > 1000
        || !(1..=10_000_000).contains(&recorded.fuel)
    {
        return Err("kit/input/threshold/fuel limit".into());
    }
    let mut kit = Kit::new();
    for (name, spec) in recorded.kit {
        if name.is_empty() || name.len() > 64 || spec.impact > 1000 || spec.args.len() > 64 {
            return Err("kit verb limit".into());
        }
        kit.insert(
            name,
            Verb {
                impact: spec.impact,
                args: spec.args,
            },
        );
    }
    let parse = |source: &str| Program::parse(source, &kit).map_err(|e| format!("plan: {e:?}"));
    let mut machine = Machine::new(parse(&recorded.source)?);
    // Parse every arrival before replay. Never deserialize unchecked Programs.
    let inputs = recorded
        .inputs
        .into_iter()
        .map(|row| {
            let input = match row.input {
                RecordedInput::Tick => Input::Tick,
                RecordedInput::Outcome { id, result } => Input::Outcome { id, result },
                RecordedInput::Arrive { source } => Input::Arrive(parse(&source)?),
                RecordedInput::Stop => Input::Stop,
            };
            Ok((row.world, input))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let mut fuel = Budget::new(recorded.fuel);
    let mut effects: Vec<Vec<Effect>> = Vec::new();
    let mut trace_bytes = 0;
    for (index, (world, input)) in inputs.into_iter().enumerate() {
        let row = machine
            .apply(input, &world, &kit, recorded.threshold, &(), &mut fuel)
            .map_err(|e| format!("input {index}: {e:?}"))?;
        trace_bytes += encode(&row)?.len();
        if trace_bytes > MAX_OUTPUT {
            return Err("output byte limit".into());
        }
        effects.push(row);
    }
    let digest = format!(
        "{:x}",
        Sha256::digest(encode(&json!({"effects":effects,"machine":machine}))?)
    );
    encode(&json!({"effects":effects,"status":machine.status,"digest":digest}))
}
fn run() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or("usage: arc_replay <recording.json|->")?;
    if args.next().is_some() {
        return Err("usage: arc_replay <recording.json|->".into());
    }
    let reader: Box<dyn Read> = if path == "-" {
        Box::new(io::stdin())
    } else {
        Box::new(File::open(path).map_err(|e| e.to_string())?)
    };
    let mut bytes = Vec::new();
    reader
        .take((MAX_INPUT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_INPUT {
        return Err("input byte limit".into());
    }
    let mut output = replay(&bytes)?;
    output.push(b'\n');
    io::stdout()
        .lock()
        .write_all(&output)
        .map_err(|e| e.to_string())
}
fn main() {
    if let Err(error) = run() {
        eprintln!("arc_replay: {error}");
        std::process::exit(2);
    }
}
