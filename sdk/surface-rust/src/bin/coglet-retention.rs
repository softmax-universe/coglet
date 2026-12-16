//! Offline, caller-operated logical-time retention diagnostic. See RETENTION_CLI.md.
use coglet_surface_rust::retention_decay::{FADED_THRESHOLD, Kind, MAX_RECORDS, RetentionTable};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{Read, Write};

const MAX_INPUT_BYTES: usize = 1024 * 1024;
const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;

// Serde derives also accept positional arrays; this interface requires named
// objects so an export cannot accidentally change meaning when fields change.
struct Named<T>(T);
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Named<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for ObjectVisitor<T> {
            type Value = Named<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("named object")
            }
            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                map: M,
            ) -> Result<Self::Value, M::Error> {
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Named)
            }
        }
        deserializer.deserialize_map(ObjectVisitor(std::marker::PhantomData))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    now: f64,
    page_size: usize,
    records: Vec<Named<InputRecord>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InputRecord {
    id: String,
    kind: InputKind,
    weight: f64,
    last_use: f64,
    pinned: bool,
}

enum InputKind {
    Episode,
    Fact,
}
impl<'de> Deserialize<'de> for InputKind {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match String::deserialize(deserializer)?.as_str() {
            "episode" => Ok(Self::Episode),
            "fact" => Ok(Self::Fact),
            _ => Err(serde::de::Error::custom("invalid kind")),
        }
    }
}

#[derive(Serialize)]
struct Evidence {
    id: String,
    stability: f64,
    last_use: f64,
    pinned: bool,
    retention: f64,
}

#[derive(Serialize)]
struct Page {
    ids: Vec<String>,
    examined: usize,
    next_after: Option<String>,
}

#[derive(Serialize)]
struct Report {
    now: f64,
    faded_threshold: f64,
    records: Vec<Evidence>,
    pages: Vec<Page>,
}

// Serialize into a bounded buffer before touching stdout. All diagnostics are
// fixed strings: serde/OS errors can contain caller data and are never displayed.
struct BoundedOutput(Vec<u8>);
impl Write for BoundedOutput {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > MAX_OUTPUT_BYTES.saturating_sub(self.0.len()) {
            return Err(std::io::Error::other("output limit"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn report(input: Input) -> Result<Vec<u8>, &'static str> {
    if input.records.len() > MAX_RECORDS {
        return Err("retention: record limit");
    }
    let mut table = RetentionTable::new(MAX_RECORDS).map_err(|_| "retention: invalid records")?;
    for Named(row) in input.records {
        let kind = match row.kind {
            InputKind::Episode => Kind::Episode,
            InputKind::Fact => Kind::Fact,
        };
        // Text is deliberately not accepted or emitted by this diagnostic.
        table
            .insert(&row.id, "", kind, row.weight, row.last_use, row.pinned)
            .map_err(|_| "retention: invalid records")?;
    }
    let mut records = Vec::new();
    for row in table.snapshot() {
        let retention = table
            .retention(&row.id, input.now)
            .map_err(|_| "retention: invalid retention")?;
        records.push(Evidence {
            id: row.id,
            stability: row.stability,
            last_use: row.last_use,
            pinned: row.pinned,
            retention,
        });
    }
    let mut pages = Vec::new();
    let mut after = None;
    loop {
        let page = table
            .sweep(input.now, after.as_deref(), input.page_size)
            .map_err(|_| "retention: invalid sweep")?;
        after = page.next_after.clone();
        pages.push(Page {
            ids: page.ids,
            examined: page.examined,
            next_after: page.next_after,
        });
        if after.is_none() {
            break;
        }
    }
    let report = Report {
        now: input.now,
        faded_threshold: FADED_THRESHOLD,
        records,
        pages,
    };
    let mut output = BoundedOutput(Vec::new());
    serde_json::to_writer(&mut output, &report).map_err(|_| "retention: output limit")?;
    output
        .write_all(b"\n")
        .map_err(|_| "retention: output limit")?;
    Ok(output.0)
}

fn run() -> Result<(), &'static str> {
    let mut args = std::env::args_os().skip(1);
    let path = args
        .next()
        .ok_or("retention: usage: coglet-retention INPUT.json")?;
    if args.next().is_some() {
        return Err("retention: usage: coglet-retention INPUT.json");
    }
    let file = File::open(path).map_err(|_| "retention: input unavailable")?;
    let mut bytes = Vec::new();
    file.take((MAX_INPUT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "retention: input unavailable")?;
    if bytes.len() > MAX_INPUT_BYTES {
        return Err("retention: input limit");
    }
    // from_slice rejects invalid UTF-8, duplicate struct fields, unknown fields,
    // nonfinite/out-of-range numbers, and trailing non-whitespace data.
    let Named(input): Named<Input> =
        serde_json::from_slice(&bytes).map_err(|_| "retention: invalid input")?;
    let output = report(input)?;
    std::io::stdout()
        .lock()
        .write_all(&output)
        .map_err(|_| "retention: output unavailable")
}

fn main() {
    if let Err(message) = run() {
        eprintln!("{message}");
        std::process::exit(1);
    }
}
