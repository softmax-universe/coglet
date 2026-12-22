//! Offline observe-mode comparison of trim configs; see trim_replay.md.
use coglet_memory::context::trim::{
    Rendered, TrimConfig, TrimEntry, TrimReason, trim_conservative_after,
};
use serde::de::{DeserializeSeed, MapAccess, SeqAccess, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeSet;
use std::fmt;
use std::io::{Read, Write};
use std::marker::PhantomData;

pub const MAX_INPUT_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_ENTRIES: usize = 2048;
pub const MAX_CANDIDATES: usize = 8;
pub const MAX_FOLD_TOOLS: usize = 64;
/// Across all entries, which bounds the work of the folding rule.
pub const MAX_RESULT_IDS: usize = 8192;
const REFUSAL: &str = "trim replay refused";

/// At most `N` elements; the excess element is rejected before it is decoded.
struct Bounded<T, const N: usize>(Vec<T>);
impl<'de, T: Deserialize<'de>, const N: usize> Deserialize<'de> for Bounded<T, N> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Rows<T, const N: usize>(PhantomData<T>);
        struct Item<T>(bool, PhantomData<T>);
        impl<'de, T: Deserialize<'de>> DeserializeSeed<'de> for Item<T> {
            type Value = T;
            fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<T, D::Error> {
                if !self.0 {
                    return Err(serde::de::Error::custom("record limit"));
                }
                T::deserialize(d)
            }
        }
        impl<'de, T: Deserialize<'de>, const N: usize> Visitor<'de> for Rows<T, N> {
            type Value = Bounded<T, N>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a bounded array")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Self::Value, A::Error> {
                let mut rows = Vec::new();
                while let Some(row) = a.next_element_seed(Item(rows.len() < N, PhantomData))? {
                    rows.push(row);
                }
                Ok(Bounded(rows))
            }
        }
        d.deserialize_seq(Rows::<T, N>(PhantomData))
    }
}

/// A named JSON object; derived structs would also accept positional arrays.
struct Object<T>(T);
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Named<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Named<T> {
            type Value = Object<T>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(self, a: A) -> Result<Self::Value, A::Error> {
                T::deserialize(MapAccessDeserializer::new(a)).map(Object)
            }
        }
        d.deserialize_map(Named(PhantomData))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    id: u64,
    tool: String,
    args_sha256: String,
    output_sha256: String,
    output_bytes: u64,
    seq: u64,
    pinned: bool,
    result_ids: Bounded<u64, MAX_RESULT_IDS>,
    trimmed: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Candidate {
    name: String,
    keep_recent: usize,
    fold_tools: Bounded<String, MAX_FOLD_TOOLS>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u32,
    prefix_cut_bytes: u64,
    entries: Bounded<Object<Entry>, MAX_ENTRIES>,
    candidates: Bounded<Object<Candidate>, MAX_CANDIDATES>,
}

#[derive(Serialize)]
struct Report {
    version: u32,
    candidates: Vec<Comparison>,
}

#[derive(Serialize)]
struct Comparison {
    name: String,
    bytes_before: u64,
    bytes_after: u64,
    trimmed: ByReason,
    rendering: String,
}

#[derive(Default, Serialize)]
struct ByReason {
    duplicate: Vec<u64>,
    superseded: Vec<u64>,
    folded: Vec<u64>,
}

/// Names and tool ids are nonempty, bounded and cannot break a rendering line.
fn name(s: &str) -> Result<(), &'static str> {
    if s.is_empty() || s.len() > coglet_memory::MAX_ID_BYTES || s.chars().any(char::is_control) {
        return Err(REFUSAL);
    }
    Ok(())
}

fn digest(s: &str) -> Result<(), &'static str> {
    if s.len() != 64 || !s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(REFUSAL);
    }
    Ok(())
}

fn entries(rows: Vec<Object<Entry>>) -> Result<Vec<TrimEntry>, &'static str> {
    let mut ids = BTreeSet::new();
    let mut total_bytes = 0u64;
    let mut total_results = 0usize;
    rows.into_iter()
        .map(|Object(e)| {
            name(&e.tool)?;
            digest(&e.args_sha256)?;
            digest(&e.output_sha256)?;
            // The ladder sums sizes unchecked and its stubs refer to ids.
            total_bytes = total_bytes.checked_add(e.output_bytes).ok_or(REFUSAL)?;
            total_results += e.result_ids.0.len();
            if total_results > MAX_RESULT_IDS || !ids.insert(e.id) {
                return Err(REFUSAL);
            }
            Ok(TrimEntry {
                id: e.id,
                tool: e.tool,
                args_sha256: e.args_sha256,
                output_sha256: e.output_sha256,
                output_bytes: e.output_bytes,
                seq: e.seq,
                pinned: e.pinned,
                result_ids: e.result_ids.0,
                trimmed: e.trimmed,
            })
        })
        .collect()
}

fn config(c: &Candidate) -> Result<TrimConfig, &'static str> {
    name(&c.name)?;
    if c.keep_recent > MAX_ENTRIES {
        return Err(REFUSAL);
    }
    let mut fold_tools = BTreeSet::new();
    for tool in &c.fold_tools.0 {
        name(tool)?;
        if !fold_tools.insert(tool.clone()) {
            return Err(REFUSAL);
        }
    }
    Ok(TrimConfig {
        keep_recent: c.keep_recent,
        fold_tools,
    })
}

/// All failures are payload-free and return no report bytes. Nothing is applied.
pub fn process(input: &[u8]) -> Result<Vec<u8>, &'static str> {
    if input.len() > MAX_INPUT_BYTES {
        return Err(REFUSAL);
    }
    // `from_slice` also refuses trailing input.
    let Object(request) =
        serde_json::from_slice::<Object<Request>>(input).map_err(|_| REFUSAL)?;
    if request.version != 1 || request.candidates.0.is_empty() {
        return Err(REFUSAL);
    }
    let entries = entries(request.entries.0)?;
    let mut names = BTreeSet::new();
    let mut candidates = Vec::new();
    for Object(candidate) in request.candidates.0 {
        let cfg = config(&candidate)?;
        if !names.insert(candidate.name.clone()) {
            return Err(REFUSAL);
        }
        let outcome = trim_conservative_after(request.prefix_cut_bytes, &entries, &cfg);
        let mut trimmed = ByReason::default();
        for (entry, rendered) in entries.iter().zip(&outcome.rendered) {
            if let Rendered::Stub { reason, .. } = rendered {
                match reason {
                    TrimReason::Duplicate => &mut trimmed.duplicate,
                    TrimReason::Superseded => &mut trimmed.superseded,
                    TrimReason::Folded => &mut trimmed.folded,
                }
                .push(entry.id);
            }
        }
        candidates.push(Comparison {
            name: candidate.name,
            bytes_before: outcome.bytes_before,
            bytes_after: outcome.bytes_after,
            trimmed,
            rendering: outcome.render(&entries),
        });
    }
    let mut output = serde_json::to_vec(&Report {
        version: 1,
        candidates,
    })
    .map_err(|_| REFUSAL)?;
    output.push(b'\n');
    if output.len() > MAX_OUTPUT_BYTES {
        return Err(REFUSAL);
    }
    Ok(output)
}

fn run() -> Result<(), &'static str> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or(REFUSAL)?;
    if args.next().is_some() {
        return Err(REFUSAL);
    }
    let file = std::fs::File::open(path).map_err(|_| REFUSAL)?;
    let mut input = Vec::new();
    file.take((MAX_INPUT_BYTES + 1) as u64)
        .read_to_end(&mut input)
        .map_err(|_| REFUSAL)?;
    let output = process(&input)?;
    std::io::stdout()
        .lock()
        .write_all(&output)
        .map_err(|_| REFUSAL)
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
