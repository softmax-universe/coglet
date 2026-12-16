//! Offline recording host: the only guest logic is coglet_face::wake.
use coglet_face::{
    MAX_STATE_BYTES, STATE_PATH,
    projection::{CONFIG, SNAPSHOT},
    wake,
};
use coglet_guest_rust::{Action, Context, Event, Host, HostError, Operation};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    io::{Read, Write},
};

const MAX_INPUT: usize = 262_144;
const MAX_OUTPUT: usize = 2_097_152;
const MAX_BATCHES: usize = 32;
const MAX_EVENTS: usize = 32;
const MAX_EVENT_BYTES: usize = 8192;
const MAX_ACTIONS: usize = 128;
const MAX_CALLS: usize = 512;
const MAX_FILE: usize = 65_536;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recording {
    config: Value,
    batches: Vec<Batch>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    step: u64,
    logical_time: u64,
    seed: u64,
    events: Vec<Event>,
    /// Test a host refusal after earlier emits/writes in the same wake.
    #[serde(default)]
    refuse_emit: Option<usize>,
}
#[derive(Clone, Default)]
struct Files(BTreeMap<String, Vec<u8>>);
struct Overlay {
    files: Files,
    actions: Vec<Action>,
    calls: usize,
    emits: usize,
    refuse_emit: Option<usize>,
}
impl Overlay {
    fn tick(&mut self) -> Result<(), HostError> {
        self.calls += 1;
        if self.calls > MAX_CALLS {
            Err(HostError::ResourceExhausted)
        } else {
            Ok(())
        }
    }
}
impl Host for Overlay {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        if self.tick().is_err() || op != Operation::Emit || bytes.len() > MAX_FILE {
            return 2;
        }
        self.emits += 1;
        if self.refuse_emit == Some(self.emits) || self.actions.len() >= MAX_ACTIONS {
            return 2;
        }
        let Ok(frame) = coglet_types::decode("action", bytes) else {
            return 1;
        };
        let Ok(action) = frame.deserialized::<Action>() else {
            return 1;
        };
        // These are proposals only. In particular, speech is never played and
        // no work, provider, timer, log, or asynchronous read is dispatched.
        if !matches!(
            action.capability.as_str(),
            "face.hud" | "face.deck" | "face.chat" | "speech.speak_chunk"
        ) {
            return 2;
        }
        self.actions.push(action);
        0
    }
    fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
        self.tick()?;
        Ok(self.files.0.get(path).cloned())
    }
    fn read_file_range(
        &mut self,
        path: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        self.tick()?;
        if limit > MAX_FILE {
            return Err(HostError::ResourceExhausted);
        }
        Ok(self.files.0.get(path).map(|v| {
            let at = usize::try_from(offset).unwrap_or(usize::MAX).min(v.len());
            v[at..at.saturating_add(limit).min(v.len())].to_vec()
        }))
    }
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.tick()?;
        let limit = match path {
            STATE_PATH => MAX_STATE_BYTES,
            SNAPSHOT => MAX_FILE,
            _ => return Err(HostError::PermissionDenied),
        };
        if bytes.len() > limit {
            return Err(HostError::ResourceExhausted);
        }
        self.files.0.insert(path.into(), bytes.into());
        Ok(())
    }
}
// A deterministic, non-cryptographic drift checksum over the committed virtual
// filesystem (including config). Length framing prevents path/value ambiguity.
// It is neither authentication nor an execution/grounding authority.
fn digest(files: &Files) -> String {
    let mut hash = 0xcbf29ce484222325u64;
    for (path, bytes) in &files.0 {
        for part in [path.as_bytes(), bytes.as_slice()] {
            for b in (part.len() as u64).to_le_bytes().iter().chain(part) {
                hash = (hash ^ u64::from(*b)).wrapping_mul(0x100000001b3);
            }
        }
    }
    format!("fnv1a64:{hash:016x}")
}
#[derive(Serialize)]
struct Report {
    step: u64,
    status: Value,
    question: Value,
    proposed_actions: Vec<Action>,
    state_digest: String,
}
fn transact(files: &mut Files, batch: &Batch) -> Result<Vec<Action>, ()> {
    // Private per-wake overlay. An error discards writes AND earlier emits.
    let mut overlay = Overlay {
        files: files.clone(),
        actions: Vec::new(),
        calls: 0,
        emits: 0,
        refuse_emit: batch.refuse_emit,
    };
    wake(
        &mut Context::new(&mut overlay, batch.step, batch.logical_time, batch.seed),
        &batch.events,
    )
    .map_err(|_| ())?;
    *files = overlay.files;
    Ok(overlay.actions)
}
struct BoundedOutput(Vec<u8>);
impl Write for BoundedOutput {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > MAX_OUTPUT.saturating_sub(self.0.len()) {
            return Err(std::io::ErrorKind::FileTooLarge.into());
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn replay(raw: &[u8]) -> Result<Vec<u8>, ()> {
    if raw.len() > MAX_INPUT {
        return Err(());
    }
    let recording: Recording = serde_json::from_slice(raw).map_err(|_| ())?;
    if recording.batches.is_empty() || recording.batches.len() > MAX_BATCHES {
        return Err(());
    }
    let config = serde_json::to_vec(&recording.config).map_err(|_| ())?;
    if config.len() > 2048 {
        return Err(());
    }
    let mut previous = None;
    // Validate every batch before executing even the first wake. Payload
    // semantics deliberately remain Face's: an unoffered answer is ignored.
    for b in &recording.batches {
        if previous.is_some_and(|p| b.step <= p)
            || b.events.len() > MAX_EVENTS
            || b.logical_time > u64::MAX - 30_000_000
            || b.refuse_emit.is_some_and(|n| n == 0 || n > MAX_ACTIONS)
        {
            return Err(());
        }
        previous = Some(b.step);
        for e in &b.events {
            if serde_json::to_vec(e).map_err(|_| ())?.len() > MAX_EVENT_BYTES {
                return Err(());
            }
        }
    }
    let mut files = Files::default();
    files.0.insert(CONFIG.into(), config);
    let mut output = BoundedOutput(Vec::new());
    for b in &recording.batches {
        let actions = transact(&mut files, b)?;
        // Read Face's own projected report, never implement grounding here.
        let state: Value =
            serde_json::from_slice(files.0.get(STATE_PATH).ok_or(())?).map_err(|_| ())?;
        let report = &state["projection"]["report"];
        let row = Report {
            step: b.step,
            status: report["status"].clone(),
            question: report["question"].clone(),
            proposed_actions: actions,
            state_digest: digest(&files),
        };
        serde_json::to_writer(&mut output, &row).map_err(|_| ())?;
        output.write_all(b"\n").map_err(|_| ())?;
    }
    Ok(output.0)
}
fn run() -> Result<(), ()> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or(())?;
    if args.next().is_some() {
        return Err(());
    }
    // Never open a destination or overwrite input. Take bounds reads even if
    // the source grows after opening; metadata alone would not do that.
    let file = std::fs::File::open(path).map_err(|_| ())?;
    if !file.metadata().map_err(|_| ())?.is_file() {
        return Err(());
    }
    let mut raw = Vec::new();
    file.take((MAX_INPUT + 1) as u64)
        .read_to_end(&mut raw)
        .map_err(|_| ())?;
    let output = replay(&raw)?;
    std::io::stdout().lock().write_all(&output).map_err(|_| ())
}
fn main() {
    if run().is_err() {
        eprintln!("grounding replay failed");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rollback_discards_partial_writes_and_emits() {
        let raw = include_bytes!("../fixtures/grounding_replay.json");
        let mut r: Recording = serde_json::from_slice(raw).unwrap();
        let mut files = Files::default();
        files
            .0
            .insert(CONFIG.into(), serde_json::to_vec(&r.config).unwrap());
        let before = files.0.clone();
        r.batches[0].refuse_emit = Some(2);
        assert!(transact(&mut files, &r.batches[0]).is_err());
        assert_eq!(files.0, before);
        r.batches[0].refuse_emit = None;
        assert!(!transact(&mut files, &r.batches[0]).unwrap().is_empty());
    }
}
