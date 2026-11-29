//! Private integrity pass over the already size/depth/hash-checked pack.
//!
//! This is deliberately not a general Git repository checker. The historical
//! receiver admits only commits, regular blobs and trees (no tags or gitlinks).
//! Policy/reachability, signed archive identity and provenance remain separate
//! gates. Every stored object is checked, even one policy will later reject as
//! unreachable. No recursive graph walk or expanded-path enumeration occurs here.
use super::{Result, invalid, pack::Objects, tree};
use std::{cmp::Ordering, collections::BTreeSet};

#[cfg(test)]
#[path = "strict_tests.rs"]
mod tests;

#[path = "metadata.rs"]
mod metadata;
#[path = "modules.rs"]
mod modules;

/// Protected metadata checks apply to EVERY stored tree, including deleted
/// ancestors. Each marked blob is scanned once per kind independently of OID order.
pub(super) fn check(objects: &Objects) -> Result<()> {
    let mut module_ids = BTreeSet::new();
    let mut attributes = BTreeSet::new();
    for (id, object) in objects {
        if id != &object.oid {
            return Err(invalid("object identity index"));
        }
        match object.kind {
            "blob" => {}
            "commit" => {
                // Preserve the historical public integrity-rejection category.
                commit(&object.bytes).map_err(|_| invalid("strict fsck"))?;
                // Use the same reference interpretation as the existing policy
                // walk, including any parent-shaped extension header.
                let (root, parents) = tree::commit(object)?;
                reference(objects, &root, "tree")?;
                for parent in parents {
                    reference(objects, &parent, "commit")?;
                }
            }
            "tree" => {
                // Reuse, never relax, the historical path/mode policy. Entries
                // borrow names; auxiliary memory is linear in this one tree.
                let entries = tree::entries(object)?;
                let mut names = BTreeSet::new();
                let mut previous: Option<(&str, bool)> = None;
                for entry in entries {
                    // Strict fsck bounds each component in ALL stored trees,
                    // not merely the expanded tip path checked by policy.
                    if entry.name.len() > 4096 {
                        return Err(invalid("strict fsck"));
                    }
                    if !names.insert(entry.name) {
                        return Err(invalid("duplicate tree entry"));
                    }
                    if let Some((name, directory)) = previous
                        && order(name, directory, entry.name, entry.tree) != Ordering::Less
                    {
                        return Err(invalid("tree not sorted"));
                    }
                    previous = Some((entry.name, entry.tree));
                    let kind = metadata::classify(entry.name);
                    if kind.git || ((kind.modules || kind.attributes) && entry.tree) {
                        return Err(invalid("strict fsck"));
                    }
                    if kind.modules {
                        module_ids.insert(entry.oid);
                    }
                    if kind.attributes {
                        attributes.insert(entry.oid);
                    }
                    reference(
                        objects,
                        &entry.oid,
                        if entry.tree { "tree" } else { "blob" },
                    )?;
                }
            }
            _ => return Err(invalid("unsupported historical object type")),
        }
    }
    for id in attributes {
        // Reference kind/existence was checked above before borrowing bytes.
        metadata::attributes(&objects[&id].bytes)?;
    }
    for id in module_ids {
        if !modules::check(&objects[&id].bytes) {
            return Err(invalid("strict fsck"));
        }
    }
    Ok(())
}

fn reference(objects: &Objects, id: &[u8; 20], kind: &str) -> Result<()> {
    if *id == [0; 20] {
        return Err(invalid("null object reference"));
    }
    match objects.get(id) {
        Some(object) if object.kind == kind => Ok(()),
        Some(_) => Err(invalid("object reference type")),
        None => Err(invalid("missing object reference")),
    }
}

// Git orders a directory as though its name had a trailing slash, not as a
// plain byte string. Name uniqueness is checked independently: file/directory
// duplicates need not be adjacent in this order (foo, foo.bar, foo/).
fn order(a: &str, a_tree: bool, b: &str, b_tree: bool) -> Ordering {
    a.bytes()
        .chain(std::iter::once(if a_tree { b'/' } else { 0 }))
        .cmp(
            b.bytes()
                .chain(std::iter::once(if b_tree { b'/' } else { 0 })),
        )
}

fn oid(line: &[u8], prefix: &[u8]) -> Result<()> {
    let text = line
        .strip_prefix(prefix)
        .ok_or_else(|| invalid("commit header order"))?;
    if text.len() != 40 || !text.iter().all(u8::is_ascii_hexdigit) {
        return Err(invalid("commit reference header"));
    }
    Ok(())
}

fn commit(raw: &[u8]) -> Result<()> {
    // Strict historical fsck rejects NUL even in the message. Do not decode,
    // canonicalize, or rewrite any retained signed commit bytes.
    if raw.contains(&0) {
        return Err(invalid("NUL in commit"));
    }
    let header = match raw.windows(2).position(|w| w == b"\n\n") {
        Some(end) => &raw[..end + 1],
        None if raw.ends_with(b"\n") => raw,
        None => return Err(invalid("unterminated commit header")),
    };
    let mut lines = header
        .strip_suffix(b"\n")
        .unwrap()
        .split(|b| *b == b'\n')
        .peekable();
    oid(
        lines.next().ok_or_else(|| invalid("commit tree"))?,
        b"tree ",
    )?;
    while lines
        .peek()
        .is_some_and(|line| line.starts_with(b"parent "))
    {
        oid(lines.next().unwrap(), b"parent ")?;
    }
    let author = lines
        .next()
        .and_then(|line| line.strip_prefix(b"author "))
        .ok_or_else(|| invalid("commit author"))?;
    identity(author)?;
    let committer = lines
        .next()
        .and_then(|line| line.strip_prefix(b"committer "))
        .ok_or_else(|| invalid("commit committer"))?;
    identity(committer)?;
    // Remaining headers are intentionally opaque, including signed multiline
    // gpgsig/mergetag, encoding and unknown extensions, as in strict fsck.
    Ok(())
}

fn identity(raw: &[u8]) -> Result<()> {
    let open = raw
        .iter()
        .position(|b| matches!(b, b'<' | b'>'))
        .filter(|i| *i > 0 && raw[*i] == b'<' && raw[*i - 1] == b' ')
        .ok_or_else(|| invalid("commit identity name"))?;
    let after = &raw[open + 1..];
    let close = after
        .iter()
        .position(|b| matches!(b, b'<' | b'>'))
        .filter(|i| after[*i] == b'>')
        .ok_or_else(|| invalid("commit identity email"))?;
    let date = after[close + 1..]
        .strip_prefix(b" ")
        .ok_or_else(|| invalid("commit identity date separator"))?;
    // Preserve the historical allowance for extra SP/TAB before the date,
    // but not a sign, leading zeroes, or other whitespace.
    let whitespace = date
        .iter()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .count();
    let date = &date[whitespace..];
    if date.first().is_none_or(|b| !b.is_ascii_digit()) {
        return Err(invalid("commit identity date"));
    }
    let digits = date.iter().take_while(|b| b.is_ascii_digit()).count();
    if digits > 1 && date[0] == b'0' {
        return Err(invalid("zero padded commit date"));
    }
    let mut timestamp = 0u64;
    for digit in &date[..digits] {
        timestamp = timestamp
            .checked_mul(10)
            .and_then(|n| n.checked_add(u64::from(*digit - b'0')))
            .filter(|n| *n <= i64::MAX as u64)
            .ok_or_else(|| invalid("commit date overflow"))?;
    }
    let zone = &date[digits..];
    if zone.len() != 6
        || zone[0] != b' '
        || !matches!(zone[1], b'+' | b'-')
        || !zone[2..].iter().all(u8::is_ascii_digit)
    {
        return Err(invalid("commit timezone"));
    }
    Ok(())
}
