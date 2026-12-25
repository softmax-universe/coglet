//! Adversarial WAL forgery and activation regressions for the durable `/logs`
//! stream: exact prefix+appended-byte proof, empty-file semantics, the durable
//! activation marker and legacy-prefix leniency.
use super::*;
use coglet_types::Value as V;
use std::path::Path;

fn log_setup() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "log")
        .unwrap()["steps"][0]["send"]
        .clone()
}

/// Writes full cumulative file contents through the append-only guest seam.
struct Writes(Vec<(&'static str, Vec<u8>)>);
impl Engine for Writes {
    fn execute(&mut self, _: &Value, host: &mut StepHost) -> Result<EngineReport> {
        for (path, bytes) in &self.0 {
            host.guest_write(path, bytes)?;
        }
        Ok(EngineReport {
            usage: json!({"compute":10,"memory_pages":1,"wall_time_us":20,"host_bytes":0}),
            failure: None,
        })
    }
}

fn run_writes(
    service: &mut RuntimeService,
    setup: &Value,
    seq: u64,
    writes: Vec<(&'static str, &[u8])>,
) -> Value {
    let mut event = setup["inputs"]["events"][0].clone();
    event["seq"] = json!(seq);
    event["logical_time"] = json!(10 + seq);
    service.enqueue(event).unwrap();
    let mut context = setup["inputs"].clone();
    context["logical_time"] = json!(10 + seq);
    let writes = writes.into_iter().map(|(p, b)| (p, b.to_vec())).collect();
    service
        .run_next(&context, &mut Writes(writes))
        .unwrap()
        .unwrap()
}

type Frame = Vec<(V, V)>;
fn key(name: &str) -> V {
    V::Text(name.into())
}
fn take(frame: &mut Frame, name: &str) -> Option<V> {
    let at = frame.iter().position(|(k, _)| *k == key(name))?;
    Some(frame.remove(at).1)
}
fn field<'a>(frame: &'a mut Frame, name: &str) -> &'a mut V {
    &mut frame.iter_mut().find(|(k, _)| *k == key(name)).unwrap().1
}
fn edit_state(frame: &mut Frame, edit: impl FnOnce(&mut Value)) {
    let slot = field(frame, "state");
    let mut state: Value = slot.deserialized().unwrap();
    edit(&mut state);
    *slot = crate::profile_value(&state, 0).unwrap();
}
fn read_frames(path: &Path) -> Vec<Frame> {
    let raw = std::fs::read(path).unwrap();
    let mut rest = &raw[..];
    let mut frames = vec![];
    while !rest.is_empty() {
        let n = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
        let V::Map(mut entries) = coglet_types::decode_profile(&rest[4..4 + n]).unwrap() else {
            panic!("frame is not a map")
        };
        take(&mut entries, "hash");
        frames.push(entries);
        rest = &rest[4 + n..];
    }
    frames
}
/// Re-seal frames with a valid checksum chain, exactly as the writer does for
/// each frame kind, so only the semantic forgery under test can fail `open`.
fn write_frames(path: &Path, frames: Vec<Frame>) {
    let mut previous = V::Null;
    let mut out = Vec::new();
    for mut frame in frames {
        *field(&mut frame, "previous") = previous.clone();
        let sealed = frame
            .iter()
            .any(|(k, _)| *k == key("log_stream_version") || *k == key("db_record"));
        let hash = if sealed {
            digest(&coglet_types::encode_profile(&V::Map(frame.clone())).unwrap())
        } else {
            let json: Value = V::Map(frame.clone()).deserialized().unwrap();
            digest(&cbor(&json).unwrap())
        };
        frame.push((key("hash"), V::Text(hash.clone())));
        let raw = coglet_types::encode_profile(&V::Map(frame)).unwrap();
        out.extend_from_slice(&(raw.len() as u32).to_be_bytes());
        out.extend_from_slice(&raw);
        previous = V::Text(hash);
    }
    std::fs::write(path, out).unwrap();
}
fn open_error(path: &Path) -> String {
    match DurableStore::open(path) {
        Ok(_) => panic!("forged WAL opened"),
        Err(error) => error,
    }
}
fn hex_of(bytes: &[u8]) -> String {
    hex::encode(bytes)
}

#[test]
fn same_length_forged_log_bytes_are_refused_live_and_on_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("w.wal");
    let setup = log_setup();
    let mut service = RuntimeService::open(&wal, &setup, 8).unwrap();
    run_writes(&mut service, &setup, 0, vec![("/logs/stdout", b"AAAA")]);
    run_writes(&mut service, &setup, 1, vec![("/logs/stdout", b"AAAAxy")]);
    // Live: a commit that rewrites the old prefix (same length, no entries).
    let before = std::fs::metadata(&wal).unwrap().len();
    let mut forged = serde_json::to_value(&service.state).unwrap();
    forged["runtime"]["files"]["/logs/stdout"] = json!(hex_of(b"BBBBxy"));
    let error = service.store.commit(&forged, None).unwrap_err();
    assert!(error.contains("does not account"), "{error}");
    // Live: right length, right entry, wrong prefix.
    let appends = [crate::LogAppend {
        path: "/logs/stdout".into(),
        file_offset: 6,
        bytes: b"zz".to_vec(),
    }];
    let delta = crate::log_stream::Delta::from_appends(&appends).unwrap();
    let mut grown = serde_json::to_value(&service.state).unwrap();
    grown["runtime"]["files"]["/logs/stdout"] = json!(hex_of(b"BBBBxyzz"));
    let record = service.records().last().unwrap().clone();
    assert!(
        service
            .store
            .commit_with_logs(&grown, Some(&record), &delta)
            .is_err()
    );
    assert_eq!(std::fs::metadata(&wal).unwrap().len(), before);
    drop(service);

    let good = std::fs::read(&wal).unwrap();
    DurableStore::open(&wal).unwrap();
    // Reopen: the frame's state says BBBBxy but the stream says AAAA + "xy".
    let mut frames = read_frames(&wal);
    edit_state(frames.last_mut().unwrap(), |state| {
        state["runtime"]["files"]["/logs/stdout"] = json!(hex_of(b"BBBBxy"));
    });
    write_frames(&wal, frames);
    assert!(open_error(&wal).contains("does not account"));
    // Reopen: state is honest but the delta bytes differ from the state's.
    std::fs::write(&wal, &good).unwrap();
    let mut frames = read_frames(&wal);
    let V::Text(text) = field(frames.last_mut().unwrap(), "log_stream") else {
        panic!("last frame has no delta")
    };
    *text = text.replace(&hex_of(b"xy"), &hex_of(b"zz"));
    write_frames(&wal, frames);
    assert!(open_error(&wal).contains("does not account"));
    // Untouched frames still open (the forgeries above are the only cause).
    std::fs::write(&wal, &good).unwrap();
    DurableStore::open(&wal).unwrap();
}

#[test]
fn empty_log_file_creation_commits_reopens_and_later_appends_from_zero() {
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("w.wal");
    let setup = log_setup();
    let mut service = RuntimeService::open(&wal, &setup, 8).unwrap();
    let first = run_writes(&mut service, &setup, 0, vec![("/logs/empty", b"")]);
    assert_eq!(first["journal"]["status"], "committed");
    assert_eq!(service.log_highwater(), 0, "nothing was appended");
    drop(service);
    let mut service = RuntimeService::open(&wal, &setup, 8).unwrap();
    assert_eq!(service.log_highwater(), 0);
    let second = run_writes(&mut service, &setup, 1, vec![("/logs/empty", b"hi")]);
    assert_eq!(second["journal"]["status"], "committed");
    let raw = service.read_log(0, 1 << 20).unwrap();
    assert_eq!(
        String::from_utf8(raw.clone()).unwrap(),
        "{\"file_offset\":0,\"hex\":\"6869\",\"path\":\"/logs/empty\"}\n"
    );
    drop(service);
    let service = RuntimeService::open(&wal, &setup, 8).unwrap();
    assert_eq!(service.read_log(0, 1 << 20).unwrap(), raw);
}

#[test]
fn modern_frames_without_the_delta_or_marker_are_refused_even_with_no_entries() {
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("w.wal");
    let setup = log_setup();
    let mut service = RuntimeService::open(&wal, &setup, 8).unwrap();
    run_writes(&mut service, &setup, 0, vec![("/logs/stdout", b"abc")]);
    run_writes(&mut service, &setup, 1, vec![("/logs/stdout", b"abcdef")]);
    drop(service);
    let good = std::fs::read(&wal).unwrap();
    let delta_frames: Vec<usize> = read_frames(&wal)
        .iter()
        .enumerate()
        .filter(|(_, f)| f.iter().any(|(k, _)| *k == key("log_stream")))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(delta_frames.len(), 2);

    // Missing delta on a frame that grew /logs (marker kept).
    let mut frames = read_frames(&wal);
    take(&mut frames[delta_frames[1]], "log_stream");
    write_frames(&wal, frames);
    assert!(open_error(&wal).contains("does not account"));

    // Downgrade: marker and delta removed from a frame after activation.
    std::fs::write(&wal, &good).unwrap();
    let mut frames = read_frames(&wal);
    take(&mut frames[delta_frames[1]], "log_stream");
    take(&mut frames[delta_frames[1]], "log_stream_version");
    write_frames(&wal, frames);
    assert!(open_error(&wal).contains("lacks the marker"));

    // A no-delta, no-record frame (enqueue) smuggling a new log file in.
    std::fs::write(&wal, &good).unwrap();
    let mut frames = read_frames(&wal);
    let plain = (1..frames.len())
        .find(|i| !delta_frames.contains(i))
        .unwrap();
    edit_state(&mut frames[plain], |state| {
        state["runtime"]["files"]["/logs/sneaky"] = json!(hex_of(b"x"));
    });
    write_frames(&wal, frames);
    assert!(open_error(&wal).contains("does not account"));

    // A delta without the marker is not a valid frame either.
    std::fs::write(&wal, &good).unwrap();
    let mut frames = read_frames(&wal);
    take(&mut frames[delta_frames[0]], "log_stream_version");
    write_frames(&wal, frames);
    assert!(open_error(&wal).contains("without the version marker"));
    std::fs::write(&wal, &good).unwrap();
    DurableStore::open(&wal).unwrap();
}

#[test]
fn legacy_prefix_is_lenient_only_before_activation_and_never_backfilled() {
    let dir = tempfile::tempdir().unwrap();
    let wal = dir.path().join("w.wal");
    let mut setup = log_setup();
    setup["initial_files"]["/logs/stdout"] = json!(hex_of(b"legacy"));
    let mut service = RuntimeService::open(&wal, &setup, 8).unwrap();
    run_writes(&mut service, &setup, 0, vec![]);
    run_writes(
        &mut service,
        &setup,
        1,
        vec![("/logs/stdout", b"legacynew")],
    );
    run_writes(&mut service, &setup, 2, vec![]);
    drop(service);
    let mut frames = read_frames(&wal);
    let activation = frames
        .iter()
        .position(|f| f.iter().any(|(k, _)| *k == key("log_stream")))
        .unwrap();
    assert!(activation > 1);
    // Everything before the first delta frame is genuine legacy history: strip
    // the marker, then scribble on the legacy /logs bytes between legacy frames
    // (which have no recorded order to verify) while leaving the last one honest.
    for frame in &mut frames[..activation] {
        take(frame, "log_stream_version");
        // Materialize the physical-only journal factoring before synthesizing
        // a genuine pre-marker legacy frame.
        if let Some(delta) = take(frame, "journal_delta_v2") {
            let state: Value = field(frame, "state").deserialized().unwrap();
            let delta: Value = delta.deserialized().unwrap();
            let files = &state["runtime"]["files"];
            let basis = json!({"input_files":files,"output_files":files});
            let mut record = crate::journal::state_delta::apply_compact(&basis, &delta).unwrap();
            crate::journal::state_delta::boundary_fields(
                &mut record["boundary"],
                files,
                true,
                crate::journal::state_delta::Basis::Files,
            )
            .unwrap();
            *field(frame, "journal") = crate::profile_value(&record, 0).unwrap();
        }
    }
    edit_state(&mut frames[activation - 2], |state| {
        state["runtime"]["files"]["/logs/stdout"] = json!(hex_of(b"scribble"));
    });
    write_frames(&wal, frames);
    let store = DurableStore::open(&wal).unwrap();
    // No order was fabricated for the legacy prefix: only the real append exists.
    assert_eq!(
        store.log_read(0, 1 << 20).unwrap(),
        b"{\"file_offset\":6,\"hex\":\"6e6577\",\"path\":\"/logs/stdout\"}\n"
    );
    drop(store);
    // After activation a legacy-format frame is refused (no downgrade).
    let mut frames = read_frames(&wal);
    let last = frames.len() - 1;
    take(&mut frames[last], "log_stream_version");
    take(&mut frames[last], "log_stream");
    write_frames(&wal, frames);
    assert!(open_error(&wal).contains("lacks the marker"));
}
