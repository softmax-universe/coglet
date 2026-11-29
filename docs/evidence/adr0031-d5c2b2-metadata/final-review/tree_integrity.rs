use super::pack::{Object, Objects};
use super::{Job, Result, invalid, resource};
use std::collections::{BTreeMap, BTreeSet};

fn oid(text: &[u8]) -> Result<[u8; 20]> {
    let mut out = [0; 20];
    hex::decode_to_slice(text, &mut out).map_err(|_| invalid("object reference"))?;
    Ok(out)
}
fn get<'a>(objects: &'a Objects, id: &[u8; 20], kind: &str) -> Result<&'a Object> {
    let object = objects.get(id).ok_or_else(|| invalid("missing object"))?;
    if object.kind != kind {
        return Err(invalid("object type"));
    }
    Ok(object)
}
pub(super) struct Entry<'a> {
    pub(super) name: &'a str,
    pub(super) tree: bool,
    pub(super) executable: bool,
    pub(super) oid: [u8; 20],
}
pub(super) fn entries(object: &Object) -> Result<Vec<Entry<'_>>> {
    let mut raw = object.bytes.as_slice();
    let mut result = Vec::new();
    while !raw.is_empty() {
        let space = raw
            .iter()
            .position(|b| *b == b' ')
            .ok_or_else(|| invalid("tree mode"))?;
        let executable = &raw[..space] == b"100755";
        let tree = match &raw[..space] {
            b"40000" => true,
            b"100644" | b"100755" => false,
            _ => return Err(invalid("symlink/gitlink/tree mode")),
        };
        raw = &raw[space + 1..];
        let nul = raw
            .iter()
            .position(|b| *b == 0)
            .ok_or_else(|| invalid("tree name"))?;
        let name = std::str::from_utf8(&raw[..nul]).map_err(|_| invalid("tree name encoding"))?;
        let lower = name.to_ascii_lowercase();
        if name.is_empty()
            || matches!(name, "." | "..")
            || name.contains(['/', '\\', ':'])
            || name.chars().any(|c| c.is_control())
            || name.ends_with([' ', '.'])
            || matches!(
                lower.as_str(),
                ".git" | ".gitattributes" | ".gitmodules" | "data" | "git~1"
            )
        {
            return Err(invalid("forbidden tree path"));
        }
        raw = &raw[nul + 1..];
        if raw.len() < 20 {
            return Err(invalid("truncated tree"));
        }
        result.push(Entry {
            name,
            tree,
            executable,
            oid: raw[..20].try_into().unwrap(),
        });
        raw = &raw[20..];
    }
    Ok(result)
}
pub(super) fn commit(object: &Object) -> Result<([u8; 20], Vec<[u8; 20]>)> {
    let mut lines = object.bytes.split(|b| *b == b'\n');
    let line = lines.next().ok_or_else(|| invalid("commit tree"))?;
    let tree = oid(line
        .strip_prefix(b"tree ")
        .ok_or_else(|| invalid("commit tree"))?)?;
    let mut parents = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some(parent) = line.strip_prefix(b"parent ") {
            parents.push(oid(parent)?);
        }
    }
    Ok((tree, parents))
}
