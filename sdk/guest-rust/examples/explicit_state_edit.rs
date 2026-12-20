//! Offline editor only: no Host, Context, persistence or LLM dispatch.
use coglet_guest_rust::explicit_state::{ExplicitState, MAX_BYTES, MAX_KEY_BYTES};
use coglet_types::LlmRequest;
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

const MAX_OPS: usize = 64;
const MAX_OPS_BYTES: usize = 65536;
const MAX_REQUEST_BYTES: usize = 16384;
const MAX_OUTPUT_BYTES: usize = 65536;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Edit {
    Set { key: String, value_cbor_hex: String },
    Remove { key: String },
}

#[derive(Serialize)]
struct Output {
    slot_cbor_hex: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    preview_cbor_hex: Option<String>,
}

fn read_bounded(path: &Path, cap: usize) -> Result<Vec<u8>> {
    // Allocate once with a finite ceiling; take reads at most cap + 1 bytes,
    // including for special files or files that grow after opening.
    let mut bytes = Vec::with_capacity(cap + 1);
    File::open(path)
        .map_err(|_| "input read failed")?
        .take((cap + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "input read failed")?;
    if bytes.len() > cap {
        return Err("input exceeds limit");
    }
    Ok(bytes)
}

fn decode_hex(text: &str) -> Result<Vec<u8>> {
    if text.len() > MAX_BYTES * 2 || !text.len().is_multiple_of(2) {
        return Err("invalid value hex");
    }
    hex::decode(text).map_err(|_| "invalid value hex")
}

// serde_json writes into this bounded buffer; never emit any payload until
// every edit, optional preview, and output serialization has succeeded.
struct BoundedOutput(Vec<u8>);
impl Write for BoundedOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_OUTPUT_BYTES - self.0.len() {
            return Err(io::Error::other("output exceeds limit"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let slot = args
        .next()
        .ok_or("expected SLOT.cbor EDITS.jsonl [REQUEST.cbor]")?;
    let edits = args
        .next()
        .ok_or("expected SLOT.cbor EDITS.jsonl [REQUEST.cbor]")?;
    let request = args.next();
    if args.next().is_some() {
        return Err("too many arguments");
    }
    let mut state = ExplicitState::from_canonical(&read_bounded(Path::new(&slot), MAX_BYTES)?)
        .map_err(|_| "invalid canonical slot")?;
    let raw = read_bounded(Path::new(&edits), MAX_OPS_BYTES)?;
    let text = std::str::from_utf8(&raw).map_err(|_| "invalid edits")?;
    // Count before collecting/deserializing. Blank lines are not operations.
    if text.lines().filter(|line| !line.trim().is_empty()).count() > MAX_OPS {
        return Err("too many operations");
    }
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let edit: Edit = serde_json::from_str(line).map_err(|_| "invalid edit")?;
        let key = match &edit {
            Edit::Set { key, .. } | Edit::Remove { key } => key,
        };
        if key.is_empty() || key.len() > MAX_KEY_BYTES {
            return Err("invalid key");
        }
        match edit {
            Edit::Set {
                key,
                value_cbor_hex,
            } => {
                let value = coglet_types::decode_profile(&decode_hex(&value_cbor_hex)?)
                    .map_err(|_| "invalid profile value")?;
                state.set(&key, value).map_err(|_| "state edit refused")?;
            }
            Edit::Remove { key } => {
                state.remove(&key);
            }
        }
    }
    let slot_cbor_hex = hex::encode(state.canonical().map_err(|_| "invalid state")?);
    let preview_cbor_hex = if let Some(path) = request {
        let bytes = read_bounded(Path::new(&path), MAX_REQUEST_BYTES)?;
        let mut request = LlmRequest::from_cbor(&bytes).map_err(|_| "invalid request")?;
        state
            .inject(&mut request)
            .map_err(|_| "incompatible request input")?;
        Some(hex::encode(
            request.to_cbor().map_err(|_| "invalid preview")?,
        ))
    } else {
        None
    };
    let mut output = BoundedOutput(Vec::with_capacity(MAX_OUTPUT_BYTES));
    serde_json::to_writer(
        &mut output,
        &Output {
            slot_cbor_hex,
            preview_cbor_hex,
        },
    )
    .map_err(|_| "output exceeds limit")?;
    output
        .write_all(b"\n")
        .map_err(|_| "output exceeds limit")?;
    io::stdout()
        .lock()
        .write_all(&output.0)
        .map_err(|_| "output write failed")
}

fn main() {
    if let Err(error) = run() {
        eprintln!("explicit_state_edit: {error}");
        std::process::exit(1);
    }
}
