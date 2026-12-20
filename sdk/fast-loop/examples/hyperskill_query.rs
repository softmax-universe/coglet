//! Offline query of caller-exported HyperSkill rows; never executes a bundle.
use coglet_fast_loop::hyperskill::{
    MAX_BUNDLES, MAX_CAPSULES, MAX_EDGES, MAX_MEMBERS, MAX_NAME, MAX_SET, Query, Retrieval,
    ScopeContext, Store, Tables,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{Read, Write},
};

const MAX_INPUT: usize = 4 * 1024 * 1024;
const MAX_OUTPUT: usize = 128 * 1024;
const MAX_DEPTH: usize = 16;

// Local wire wrappers are deliberate: the library's context/query/table types
// accept unknown fields and sets would erase duplicates before validation.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u32,
    #[serde(deserialize_with = "object")]
    tables: WireTables,
    #[serde(deserialize_with = "object")]
    context: Context,
    #[serde(deserialize_with = "object")]
    query: WireQuery,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireTables {
    capsules: Vec<(String, u64)>,
    scope: Vec<(String, String, String)>,
    edges: Vec<(String, String)>,
    atoms: Vec<(String, String, String)>,
    requirements: Vec<(String, String, String)>,
    members: Vec<(String, u64, String, u64)>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Context {
    adapter_kind: String,
    capabilities: Vec<String>,
    domain_tags: Vec<String>,
    coglets: Vec<String>,
    tools: Vec<String>,
    facts: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireQuery {
    wanted: Vec<String>,
    max_bundles: usize,
}
#[derive(Serialize)]
struct Response {
    version: u32,
    store_digest: String,
    grounding_status: &'static str,
    retrieval: Retrieval,
}

// Serde-derived structs otherwise also accept positional JSON arrays.
fn object<'de, D, T>(de: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Object<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Object<T> {
        type Value = T;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a named object")
        }
        fn visit_map<M: serde::de::MapAccess<'de>>(self, map: M) -> Result<T, M::Error> {
            T::deserialize(serde::de::value::MapAccessDeserializer::new(map))
        }
    }
    de.deserialize_map(Object(std::marker::PhantomData))
}

fn name(s: &str) -> Result<(), &'static str> {
    if s.is_empty()
        || s.len() > MAX_NAME
        || !s.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-' | b':')
        })
    {
        return Err("invalid name");
    }
    Ok(())
}
fn set(values: Vec<String>) -> Result<BTreeSet<String>, &'static str> {
    if values.len() > MAX_SET {
        return Err("set bound");
    }
    let mut out = BTreeSet::new();
    for value in values {
        name(&value)?;
        if !out.insert(value) {
            return Err("duplicate set value");
        }
    }
    Ok(out)
}

// A bounded lexical pass limits nesting before serde allocates/parses. Full
// syntax, escaping, duplicate object fields and trailing bytes are checked by
// the strict typed decoder, not by this pass.
fn nesting(bytes: &[u8]) -> Result<(), &'static str> {
    let (mut depth, mut quoted, mut escaped) = (0usize, false, false);
    for &b in bytes {
        if quoted {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                quoted = false;
            }
        } else {
            match b {
                b'"' => quoted = true,
                b'{' | b'[' => {
                    depth += 1;
                    if depth > MAX_DEPTH {
                        return Err("nesting bound");
                    }
                }
                b'}' | b']' => depth = depth.checked_sub(1).ok_or("invalid JSON")?,
                _ => {}
            }
        }
    }
    Ok(())
}

fn query(bytes: &[u8]) -> Result<Vec<u8>, &'static str> {
    nesting(bytes)?;
    let mut decoder = serde_json::Deserializer::from_slice(bytes);
    let r: Request = object(&mut decoder).map_err(|_| "invalid request")?;
    decoder.end().map_err(|_| "invalid request")?;
    if r.version != 1 {
        return Err("unsupported version");
    }
    let t = r.tables;
    if t.capsules.len() > MAX_CAPSULES
        || t.edges.len() > MAX_EDGES
        || t.scope.len() > MAX_CAPSULES * 4 * MAX_SET
        || t.atoms.len() > MAX_EDGES * 2 * MAX_SET
        || t.requirements.len() > MAX_EDGES * 2 * MAX_SET
        || t.members.len() > MAX_EDGES * MAX_MEMBERS
    {
        return Err("table row bound");
    }
    let tables = Tables {
        capsules: t.capsules,
        scope: t.scope,
        edges: t.edges,
        atoms: t.atoms,
        requirements: t.requirements,
        members: t.members,
    };
    // Canonicalization, row validation, revision handling and retrieval belong
    // to the existing library. Never echo its payload-bearing errors.
    let store = Store::from_tables(&tables).map_err(|_| "invalid tables")?;
    name(&r.context.adapter_kind)?;
    let ctx = ScopeContext {
        adapter_kind: r.context.adapter_kind,
        capabilities: set(r.context.capabilities)?,
        domain_tags: set(r.context.domain_tags)?,
        coglets: set(r.context.coglets)?,
        tools: set(r.context.tools)?,
        facts: set(r.context.facts)?,
    };
    if !(1..=MAX_BUNDLES).contains(&r.query.max_bundles) {
        return Err("bundle bound");
    }
    let q = Query {
        wanted: set(r.query.wanted)?,
        max_bundles: r.query.max_bundles,
    };
    let retrieval = store.retrieve(&ctx, &q).map_err(|_| "invalid query")?;
    let response = Response {
        version: 1,
        store_digest: store.digest().map_err(|_| "digest failed")?,
        grounding_status: "caller_supplied_not_independently_verified",
        retrieval,
    };
    let mut out = serde_json::to_vec(&response).map_err(|_| "encoding failed")?;
    out.push(b'\n');
    if out.len() > MAX_OUTPUT {
        return Err("output bound");
    }
    Ok(out)
}

fn run() -> Result<(), &'static str> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or("expected one JSON file")?;
    if args.next().is_some() {
        return Err("expected one JSON file");
    }
    // Inspect before open: opening a FIFO can block before handle metadata is
    // available. Recheck the opened handle too (the path may have changed).
    if !std::fs::metadata(&path)
        .map_err(|_| "cannot inspect input")?
        .is_file()
    {
        return Err("expected regular file");
    }
    let file = File::open(path).map_err(|_| "cannot open input")?;
    if !file
        .metadata()
        .map_err(|_| "cannot inspect input")?
        .is_file()
    {
        return Err("expected regular file");
    }
    let mut bytes = Vec::new();
    file.take((MAX_INPUT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read input")?;
    if bytes.len() > MAX_INPUT {
        return Err("input byte bound");
    }
    let output = query(&bytes)?;
    // Nothing is published until the entire input and response are validated.
    std::io::stdout()
        .lock()
        .write_all(&output)
        .map_err(|_| "cannot write output")
}
fn main() {
    if let Err(message) = run() {
        eprintln!("hyperskill_query: {message}");
        std::process::exit(1);
    }
}
