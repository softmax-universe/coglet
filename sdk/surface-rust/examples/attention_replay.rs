//! Offline inspection of an explicit recording; no scheduling or persistence.
use coglet_surface_rust::attention_context::{
    Attention, Fragment, Input, Limits, Note, Output, Prompt,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{Read, Write};

const INPUT_BYTES: u64 = 4 * 1024 * 1024;
const OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const OPERATIONS: usize = 8192;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recording {
    limits: RecordedLimits,
    system: RecordedFragment,
    presence: RecordedFragment,
    operations: Vec<Operation>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordedLimits {
    recent_us: u64,
    recent_bytes: usize,
    recent_tokens: u64,
    recent_max: usize,
    notes_max: usize,
    note_bytes: usize,
    note_tokens: u64,
}
impl From<RecordedLimits> for Limits {
    fn from(v: RecordedLimits) -> Self {
        Self {
            recent_us: v.recent_us,
            recent_bytes: v.recent_bytes,
            recent_tokens: v.recent_tokens,
            recent_max: v.recent_max,
            notes_max: v.notes_max,
            note_bytes: v.note_bytes,
            note_tokens: v.note_tokens,
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordedFragment {
    text: String,
    tokens: u64,
}
impl From<RecordedFragment> for Fragment {
    fn from(v: RecordedFragment) -> Self {
        Self {
            text: v.text,
            tokens: v.tokens,
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Operation {
    logical_us: u64,
    input: RecordedInput,
}
// Externally tagged objects deliberately avoid flatten/Value decoding, which
// would collapse duplicate keys or missing/null before schema validation.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum RecordedInput {
    Event {
        fragment: RecordedFragment,
        completed: bool,
    },
    Complete {
        seq: u64,
    },
    Presence {
        fragment: RecordedFragment,
    },
    Begin {},
    Note {
        generation: u64,
        fragment: RecordedFragment,
    },
    Acknowledge {
        evicted_generation: u64,
        replacement_generation: u64,
        persisted: bool,
    },
    Prompt {},
}
impl From<RecordedInput> for Input {
    fn from(v: RecordedInput) -> Self {
        match v {
            RecordedInput::Event {
                fragment,
                completed,
            } => Self::Event {
                fragment: fragment.into(),
                completed,
            },
            RecordedInput::Complete { seq } => Self::Complete { seq },
            RecordedInput::Presence { fragment } => Self::Presence(fragment.into()),
            RecordedInput::Begin {} => Self::Begin,
            RecordedInput::Note {
                generation,
                fragment,
            } => Self::Note {
                generation,
                fragment: fragment.into(),
            },
            RecordedInput::Acknowledge {
                evicted_generation,
                replacement_generation,
                persisted,
            } => Self::Acknowledge {
                evicted_generation,
                replacement_generation,
                persisted,
            },
            RecordedInput::Prompt {} => Self::Prompt,
        }
    }
}
fn prompt(v: &Prompt) -> Value {
    json!({"text":v.text,"tokens":v.tokens})
}
fn note(v: &Note) -> Value {
    json!({"generation":v.generation,"first":v.first,"through":v.through,
        "fragment":{"text":v.fragment.text,"tokens":v.fragment.tokens}})
}
fn result(v: Output) -> Value {
    match v {
        Output::Event { seq } => json!({"event":{"seq":seq}}),
        Output::Completed => json!({"completed":{}}),
        Output::PresenceUpdated => json!({"presence_updated":{}}),
        Output::Summarize(s) => json!({"summarize":{"generation":s.generation,
            "first":s.first,"through":s.through,"prompt":prompt(&s.prompt)}}),
        Output::Noted { generation } => json!({"noted":{"generation":generation}}),
        Output::AwaitingPersistence { generation } => {
            json!({"awaiting_persistence":{"generation":generation}})
        }
        Output::Prompt(p) => json!({"prompt":prompt(&p)}),
    }
}
struct BoundedOutput(Vec<u8>);
impl Write for BoundedOutput {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > OUTPUT_BYTES - self.0.len() {
            return Err(std::io::Error::other("output budget exceeded"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn object_shapes(value: &Value) -> Result<(), &'static str> {
    match value {
        Value::Array(_) => Err("invalid recording schema"),
        Value::Object(fields) => {
            for value in fields.values() {
                object_shapes(value)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}
fn replay() -> Result<Vec<u8>, &'static str> {
    let mut args = std::env::args_os().skip(1);
    let path = args
        .next()
        .ok_or("usage: attention_replay RECORDING.json")?;
    if args.next().is_some() {
        return Err("usage: attention_replay RECORDING.json");
    }
    // Refuse ordinary special files before open; inputs must be trusted local
    // regular files, not concurrently replaced paths or streaming sources.
    let metadata = std::fs::metadata(&path).map_err(|_| "cannot inspect input")?;
    if !metadata.is_file() || metadata.len() > INPUT_BYTES {
        return Err("input budget or file type rejected");
    }
    let file = std::fs::File::open(path).map_err(|_| "cannot open input")?;
    if !file
        .metadata()
        .map_err(|_| "cannot inspect input")?
        .is_file()
    {
        return Err("input file type rejected");
    }
    let mut bytes = Vec::new();
    file.take(INPUT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read input")?;
    if bytes.len() as u64 > INPUT_BYTES {
        return Err("input budget exceeded");
    }
    // Serde's struct decoder also accepts positional sequences. Check object
    // shapes first; this pass is NOT the schema decoder (Value collapses keys).
    // The typed second pass below still rejects every duplicate/unknown field.
    let shape: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid recording schema")?;
    let root = shape.as_object().ok_or("invalid recording schema")?;
    let operations = root
        .get("operations")
        .and_then(Value::as_array)
        .ok_or("invalid recording schema")?;
    if operations.len() > OPERATIONS {
        return Err("operation budget exceeded");
    }
    for (key, value) in root {
        if key == "operations" {
            for operation in operations {
                object_shapes(operation)?;
            }
        } else {
            object_shapes(value)?;
        }
    }
    drop(shape);
    let recording: Recording =
        serde_json::from_slice(&bytes).map_err(|_| "invalid recording schema")?;
    if recording.operations.len() > OPERATIONS {
        return Err("operation budget exceeded");
    }
    let mut state = Attention::new(
        recording.limits.into(),
        recording.system.into(),
        recording.presence.into(),
    )
    .map_err(|_| "invalid initial attention state")?;
    let mut out = BoundedOutput(Vec::new());
    out.write_all(b"{\"checkpoints\":[")
        .map_err(|_| "output budget exceeded")?;
    for (index, op) in recording.operations.into_iter().enumerate() {
        let output = state
            .apply(op.logical_us, op.input.into())
            .map_err(|_| "operation rejected by Attention")?;
        let checkpoint = json!({"index":index,"logical_us":op.logical_us,"result":result(output),
            "prompt":prompt(&state.prompt()),"recent_sequences":state.recent_sequences(),
            "notes":state.notes().iter().map(note).collect::<Vec<_>>(),
            "pending":state.pending().map(note),"eviction":state.eviction().map(note)});
        if index != 0 {
            out.write_all(b",").map_err(|_| "output budget exceeded")?;
        }
        serde_json::to_writer(&mut out, &checkpoint).map_err(|_| "output budget exceeded")?;
    }
    out.write_all(b"]}\n")
        .map_err(|_| "output budget exceeded")?;
    Ok(out.0)
}
fn main() {
    match replay() {
        Ok(bytes) => {
            if std::io::stdout().lock().write_all(&bytes).is_err() {
                eprintln!("attention_replay: cannot write output");
                std::process::exit(1);
            }
        }
        Err(message) => {
            // Never include serde errors, path names, or recorded payload bytes.
            eprintln!("attention_replay: {message}");
            std::process::exit(1);
        }
    }
}
