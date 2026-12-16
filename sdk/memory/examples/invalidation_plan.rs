//! Offline ID-only invalidation inspection; see invalidation_plan.md.
use coglet_memory::invalidation::{self, Edge, Kind, Limits};
use serde::de::{DeserializeSeed, MapAccess, SeqAccess, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;
use std::io::{Read, Write};
use std::marker::PhantomData;

pub const MAX_INPUT_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
const REFUSAL: &str = "invalidation plan refused";

// Validate decoded IDs before copying them into caller-owned records. The raw
// JSON decoder's scratch space is independently bounded by MAX_INPUT_BYTES.
#[derive(Debug)]
struct Id(String);
impl<'de> Deserialize<'de> for Id {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct IdVisitor;
        impl Visitor<'_> for IdVisitor {
            type Value = Id;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a bounded nonempty ID")
            }
            fn visit_str<E: serde::de::Error>(self, s: &str) -> Result<Id, E> {
                if s.is_empty() || s.len() > coglet_memory::MAX_ID_BYTES {
                    return Err(E::custom("ID limit"));
                }
                Ok(Id(s.to_owned()))
            }
        }
        d.deserialize_str(IdVisitor)
    }
}

#[derive(Debug)]
struct Records<T, const N: usize>(Vec<T>);
impl<'de, T: Deserialize<'de>, const N: usize> Deserialize<'de> for Records<T, N> {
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
            type Value = Records<T, N>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a bounded array")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Self::Value, A::Error> {
                let mut rows = Vec::new();
                // No untrusted size_hint reservation; reject the excess item
                // before deserializing/allocating its contents.
                while let Some(row) = a.next_element_seed(Item(rows.len() < N, PhantomData))? {
                    rows.push(row);
                }
                Ok(Records(rows))
            }
        }
        d.deserialize_seq(Rows::<T, N>(PhantomData))
    }
}

// Derived structs otherwise accept positional arrays as well as JSON objects.
fn object<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    struct Object<T>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>> Visitor<'de> for Object<T> {
        type Value = T;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an object")
        }
        fn visit_map<A: MapAccess<'de>>(self, a: A) -> Result<T, A::Error> {
            T::deserialize(MapAccessDeserializer::new(a))
        }
    }
    d.deserialize_map(Object(PhantomData))
}

#[derive(Debug, Deserialize)]
#[serde(try_from = "String")]
enum EdgeKind {
    Provenance,
    Reachability,
    Supersedes,
}
impl TryFrom<String> for EdgeKind {
    type Error = &'static str;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        match s.as_str() {
            "provenance" => Ok(Self::Provenance),
            "reachability" => Ok(Self::Reachability),
            "supersedes" => Ok(Self::Supersedes),
            _ => Err("unknown kind"),
        }
    }
}
#[derive(Debug)]
struct Link {
    from: Id,
    to: Id,
    kind: EdgeKind,
}
impl<'de> Deserialize<'de> for Link {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fields {
            from: Id,
            to: Id,
            kind: EdgeKind,
        }
        let fields: Fields = object(d)?;
        Ok(Self {
            from: fields.from,
            to: fields.to,
            kind: fields.kind,
        })
    }
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Budget {
    nodes: usize,
    edges: usize,
    depth: usize,
    work: usize,
    output: usize,
}
impl Budget {
    fn limits(&self) -> Result<Limits, &'static str> {
        if self.nodes > invalidation::MAX_NODES
            || self.edges > invalidation::MAX_EDGES
            || self.depth > invalidation::MAX_DEPTH
            || self.work > invalidation::MAX_WORK
            || self.output > invalidation::MAX_OUTPUT
        {
            return Err(REFUSAL);
        }
        Ok(Limits {
            nodes: self.nodes,
            edges: self.edges,
            depth: self.depth,
            work: self.work,
            output: self.output,
        })
    }
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u32,
    nodes: Records<Id, { invalidation::MAX_NODES }>,
    edges: Records<Link, { invalidation::MAX_EDGES }>,
    invalidated: Records<Id, { invalidation::MAX_NODES }>,
    #[serde(deserialize_with = "object")]
    limits: Budget,
}
#[derive(Serialize)]
struct Report<'a> {
    version: u32,
    targets: Vec<(&'a str, &'a str)>,
    heads: Vec<(&'a str, Option<&'a str>)>,
}

struct Output {
    bytes: Vec<u8>,
    limit: usize,
}
impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
            return Err(std::io::Error::other("output limit"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Atomic computation: all failures are payload-free and return no report bytes.
pub fn process(input: &[u8]) -> Result<Vec<u8>, &'static str> {
    process_with_output_limit(input, MAX_OUTPUT_BYTES)
}

pub fn process_with_output_limit(
    input: &[u8],
    output_limit: usize,
) -> Result<Vec<u8>, &'static str> {
    if input.len() > MAX_INPUT_BYTES {
        return Err(REFUSAL);
    }
    let mut decoder = serde_json::Deserializer::from_slice(input);
    let request: Request = object(&mut decoder).map_err(|_| REFUSAL)?;
    decoder.end().map_err(|_| REFUSAL)?;
    if request.version != 1 {
        return Err(REFUSAL);
    }
    let limits = request.limits.limits()?;
    let nodes: Vec<_> = request.nodes.0.iter().map(|id| id.0.as_str()).collect();
    let invalidated: Vec<_> = request
        .invalidated
        .0
        .iter()
        .map(|id| id.0.as_str())
        .collect();
    let edges: Vec<_> = request
        .edges
        .0
        .iter()
        .map(|e| Edge {
            from: &e.from.0,
            to: &e.to.0,
            kind: match e.kind {
                EdgeKind::Provenance => Kind::Provenance,
                EdgeKind::Reachability => Kind::Reachability,
                EdgeKind::Supersedes => Kind::Supersedes,
            },
        })
        .collect();
    let analysis =
        invalidation::analyze(&nodes, &edges, &invalidated, limits).map_err(|_| REFUSAL)?;
    let report = Report {
        version: 1,
        targets: analysis.targets,
        heads: analysis.heads,
    };
    let mut output = Output {
        bytes: Vec::new(),
        limit: output_limit.min(MAX_OUTPUT_BYTES),
    };
    serde_json::to_writer(&mut output, &report).map_err(|_| REFUSAL)?;
    output.write_all(b"\n").map_err(|_| REFUSAL)?;
    Ok(output.bytes)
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
