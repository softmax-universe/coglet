//! Advisory offline replay; see ../MEMORY_VIEW_REPLAY.md.
use coglet_surface_rust::memory_view_projection::{
    self as view, MemoryViewGroup, MemoryViewRecord, Sharing,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{Read, Write},
};

const MAX_BYTES: usize = 1_048_576;
const MAX_NODES: usize = 50_000;
const MAX_DEPTH: usize = 8;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    provenance: String,
    records: Vec<Record>,
    readers: Vec<String>,
    snapshots: Vec<Snapshot>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    id: String,
    writer_id: String,
    witness_ids: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    id: String,
    groups: Vec<Group>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Group {
    id: String,
    sharing: Mode,
    member_ids: Vec<String>,
}
#[derive(Deserialize)]
enum Mode {
    Shared,
    PerCharacter,
}

#[derive(Serialize)]
struct Report {
    advisory: bool,
    provenance: String,
    snapshots: Vec<SnapshotReport>,
}
#[derive(Serialize)]
struct SnapshotReport {
    id: String,
    readers: Vec<ReaderReport>,
}
#[derive(Serialize)]
struct ReaderReport {
    reader_id: String,
    visible_ids: Vec<String>,
    added_ids: Vec<String>,
    removed_ids: Vec<String>,
}

// Allocation-free lexical budget before serde. Count strings (including keys),
// containers and primitive tokens. Serde subsequently checks all JSON syntax,
// UTF-8, duplicate fields, exact types, required fields and unknown fields.
fn preflight(bytes: &[u8]) -> Result<(), String> {
    let (mut depth, mut nodes) = (0usize, 0usize);
    let (mut string, mut escaped, mut primitive) = (false, false, false);
    for &b in bytes {
        if string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                string = false;
            }
            continue;
        }
        match b {
            b'"' => {
                nodes += 1;
                string = true;
                primitive = false;
            }
            b'[' | b'{' => {
                nodes += 1;
                depth += 1;
                primitive = false;
            }
            b']' | b'}' => {
                depth = depth.checked_sub(1).ok_or("unbalanced JSON")?;
                primitive = false;
            }
            b',' | b':' | b' ' | b'\n' | b'\r' | b'\t' => primitive = false,
            _ => {
                if !primitive {
                    nodes += 1;
                    primitive = true;
                }
            }
        }
        if depth > MAX_DEPTH || nodes > MAX_NODES {
            return Err("JSON structural budget exceeded".into());
        }
    }
    Ok(())
}
fn label(s: &str) -> Result<(), String> {
    if s.is_empty() || s.len() > 128 || s.chars().any(char::is_control) {
        return Err("invalid local label".into());
    }
    Ok(())
}
fn replay(input: Input) -> Result<Report, String> {
    label(&input.provenance)?;
    if input.records.len() > 512
        || input.readers.is_empty()
        || input.readers.len() > 16
        || input.snapshots.is_empty()
        || input.snapshots.len() > 16
        || input.readers.len() * input.snapshots.len() > 64
    {
        return Err("replay row budget exceeded".into());
    }
    let mut unique = BTreeSet::new();
    for reader in &input.readers {
        if !unique.insert(reader) {
            return Err("duplicate reader ID".into());
        }
    }
    let records: Vec<_> = input
        .records
        .into_iter()
        .map(|r| MemoryViewRecord {
            id: r.id,
            writer_id: r.writer_id,
            witness_ids: r.witness_ids,
        })
        .collect();
    let mut previous = vec![BTreeSet::<String>::new(); input.readers.len()];
    let mut reports = Vec::new();
    let mut snapshot_ids = BTreeSet::new();
    for snapshot in input.snapshots {
        label(&snapshot.id)?;
        if !snapshot_ids.insert(snapshot.id.clone()) {
            return Err("duplicate snapshot ID".into());
        }
        let groups: Vec<_> = snapshot
            .groups
            .into_iter()
            .map(|g| MemoryViewGroup {
                id: g.id,
                sharing: match g.sharing {
                    Mode::Shared => Sharing::Shared,
                    Mode::PerCharacter => Sharing::PerCharacter,
                },
                member_ids: g.member_ids,
            })
            .collect();
        let mut readers = Vec::new();
        for (index, reader) in input.readers.iter().enumerate() {
            // Shipped SDK semantics validate ALL metadata, including unused groups.
            let visible_ids =
                view::project(&records, reader, &groups).map_err(|e| e.to_string())?;
            let current: BTreeSet<_> = visible_ids.iter().cloned().collect();
            let added_ids = current.difference(&previous[index]).cloned().collect();
            let removed_ids = previous[index].difference(&current).cloned().collect();
            previous[index] = current;
            readers.push(ReaderReport {
                reader_id: reader.clone(),
                visible_ids,
                added_ids,
                removed_ids,
            });
        }
        reports.push(SnapshotReport {
            id: snapshot.id,
            readers,
        });
    }
    Ok(Report {
        advisory: true,
        provenance: input.provenance,
        snapshots: reports,
    })
}
fn run() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or("usage: memory_view_replay INPUT.json")?;
    if args.next().is_some() {
        return Err("usage: memory_view_replay INPUT.json".into());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|e| e.to_string())?
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_BYTES {
        return Err("input byte budget exceeded".into());
    }
    preflight(&bytes)?;
    let input: Input = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let report = replay(input)?;
    let mut output = serde_json::to_vec(&report).map_err(|e| e.to_string())?;
    output.push(b'\n');
    // No stdout write until the entire recording has passed validation.
    std::io::stdout()
        .lock()
        .write_all(&output)
        .map_err(|e| e.to_string())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("memory_view_replay: {e}");
        std::process::exit(1);
    }
}
