//! Offline replay only. See ../LAST_SEEN_REPLAY.md for framing and limits.
use coglet_surface_rust::last_seen::LastSeenTable;
use serde::Deserialize;
use serde_json::{json, value::RawValue};
use std::io::{Read, Write};

const MAX_INPUT: usize = 4 * 1024 * 1024;
const MAX_LINE: usize = 16 * 1024;
const MAX_RECORDS: usize = 4096;
const MAX_DEPTH: usize = 8;
const MAX_OUTPUT: usize = 32 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    reader: String,
    thing: String,
    // RawValue makes this nullable field required, unlike an Option field.
    state: Box<RawValue>,
    sequence: u64,
}

// Reject excessive nesting before asking serde to parse even ignored/raw values.
fn bounded_depth(line: &str) -> bool {
    let (mut depth, mut quoted, mut escaped) = (0usize, false, false);
    for byte in line.bytes() {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
        } else {
            match byte {
                b'"' => quoted = true,
                b'{' | b'[' => {
                    depth += 1;
                    if depth > MAX_DEPTH {
                        return false;
                    }
                }
                b'}' | b']' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    true
}

struct Output(Vec<u8>);
impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > MAX_OUTPUT - self.0.len() {
            return Err(std::io::Error::other("output limit"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn replay(mut input: impl Read) -> Result<Vec<u8>, &'static str> {
    let mut bytes = Vec::new();
    input
        .by_ref()
        .take((MAX_INPUT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "input read failed")?;
    if bytes.len() > MAX_INPUT {
        return Err("input byte limit exceeded");
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| "input must be UTF-8")?;
    let mut table = LastSeenTable::default();
    let mut diffs = Vec::new();
    // A final newline is optional; interior blank lines are not records.
    for (index, line) in text.split_terminator('\n').enumerate() {
        if index >= MAX_RECORDS {
            return Err("record limit exceeded");
        }
        if line.len() > MAX_LINE {
            return Err("record byte limit exceeded");
        }
        if !line.trim_start().starts_with('{') || !bounded_depth(line) {
            return Err("invalid observation");
        }
        let observation: Observation =
            serde_json::from_str(line).map_err(|_| "invalid observation")?;
        let state: Option<String> = serde_json::from_str(observation.state.get())
            .map_err(|_| "state must be a string or null")?;
        let diff = table
            .look(
                &observation.reader,
                &observation.thing,
                state.as_deref(),
                observation.sequence,
            )
            .map_err(|_| "observation refused by last-seen table")?;
        if let Some(diff) = diff {
            diffs.push(json!({
                "reader": observation.reader, "sequence": observation.sequence,
                "thing": diff.thing, "was": diff.was, "now": diff.now
            }));
        }
    }
    let snapshot: Vec<_> = table
        .snapshot()
        .into_iter()
        .map(|row| {
            json!({
                "reader": row.reader, "thing": row.thing,
                "state": row.state, "sequence": row.sequence
            })
        })
        .collect();
    let mut output = Output(Vec::new());
    serde_json::to_writer(&mut output, &json!({"diffs": diffs, "snapshot": snapshot}))
        .map_err(|_| "output byte limit exceeded")?;
    output
        .write_all(b"\n")
        .map_err(|_| "output byte limit exceeded")?;
    Ok(output.0)
}

fn run() -> Result<(), &'static str> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or("expected one JSONL file path")?;
    if args.next().is_some() {
        return Err("expected one JSONL file path");
    }
    let file = std::fs::File::open(path).map_err(|_| "input open failed")?;
    let output = replay(file)?;
    // No stdout is published until the entire input and output validate.
    std::io::stdout()
        .lock()
        .write_all(&output)
        .map_err(|_| "output write failed")
}

fn main() {
    if let Err(error) = run() {
        eprintln!("last-seen replay: {error}");
        std::process::exit(1);
    }
}
