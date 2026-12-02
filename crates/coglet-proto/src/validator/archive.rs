//! Byte-exact historical default Git tar identity, without invoking Git.
//!
//! This is not a new export API. Only previously checked regular-file trees
//! enter this serializer, inside the existing resource-isolated helper.
use super::{Job, Result, invalid, pack::Objects, resource, tree};
use sha2::{Digest, Sha256};

const OCTAL_MAX: u64 = 0o77777777777;
const ZERO: [u8; 10240] = [0; 10240];

struct Stream<F> {
    write: F,
    size: u64,
    limit: u64,
}
impl<F: FnMut(&[u8]) -> Result<()>> Stream<F> {
    fn bytes(&mut self, bytes: &[u8]) -> Result<()> {
        let next = self
            .size
            .checked_add(bytes.len() as u64)
            .filter(|n| *n <= self.limit)
            .ok_or_else(|| resource("archive bytes"))?;
        (self.write)(bytes)?;
        self.size = next;
        Ok(())
    }
    fn zeros(&mut self, n: usize) -> Result<()> {
        let mut remaining = n;
        while remaining > 0 {
            let take = remaining.min(ZERO.len());
            self.bytes(&ZERO[..take])?;
            remaining -= take;
        }
        Ok(())
    }
    fn payload(&mut self, bytes: &[u8]) -> Result<()> {
        self.bytes(bytes)?;
        self.zeros((512 - bytes.len() % 512) % 512)
    }
    fn header(
        &mut self,
        name: &[u8],
        prefix: &[u8],
        mode: u64,
        size: u64,
        time: u64,
        kind: u8,
    ) -> Result<()> {
        if name.len() > 100 || prefix.len() > 155 || size > OCTAL_MAX {
            return Err(invalid("archive header"));
        }
        let mut h = [0u8; 512];
        h[..name.len()].copy_from_slice(name);
        octal(&mut h[100..108], mode)?;
        octal(&mut h[108..116], 0)?;
        octal(&mut h[116..124], 0)?;
        octal(&mut h[124..136], size)?;
        octal(&mut h[136..148], time.min(OCTAL_MAX))?;
        h[148..156].fill(b' ');
        h[156] = kind;
        h[257..265].copy_from_slice(b"ustar\x0000");
        h[265..269].copy_from_slice(b"root");
        h[297..301].copy_from_slice(b"root");
        octal(&mut h[329..337], 0)?;
        octal(&mut h[337..345], 0)?;
        h[345..345 + prefix.len()].copy_from_slice(prefix);
        let sum = h.iter().map(|b| u64::from(*b)).sum();
        octal(&mut h[148..156], sum)?;
        self.bytes(&h)
    }
    fn entry(
        &mut self,
        path: &str,
        oid: &[u8; 20],
        mode: u64,
        time: u64,
        kind: u8,
        data: &[u8],
    ) -> Result<()> {
        let raw = path.as_bytes();
        let split = if raw.len() > 100 {
            // A trailing directory slash is part of the name, not a split point.
            raw[..raw.len().saturating_sub(1)]
                .iter()
                .enumerate()
                .rev()
                .find(|(i, b)| **b == b'/' && *i < 155 && raw.len() - i - 1 <= 100)
                .map(|(i, _)| i)
        } else {
            None
        };
        let placeholder;
        let (name, prefix) = if raw.len() <= 100 {
            (raw, &b""[..])
        } else if let Some(i) = split {
            (&raw[i + 1..], &raw[..i])
        } else {
            let pax = record("path", path);
            let header = format!("{}.paxheader", hex::encode(oid));
            self.header(header.as_bytes(), b"", 0o666, pax.len() as u64, time, b'x')?;
            self.payload(pax.as_bytes())?;
            placeholder = format!("{}.data", hex::encode(oid));
            (placeholder.as_bytes(), &b""[..])
        };
        self.header(name, prefix, mode, data.len() as u64, time, kind)?;
        self.payload(data)
    }
}
fn octal(dst: &mut [u8], n: u64) -> Result<()> {
    let text = format!("{n:0width$o}", width = dst.len() - 1);
    if text.len() != dst.len() - 1 {
        return Err(invalid("archive number"));
    }
    dst[..text.len()].copy_from_slice(text.as_bytes());
    dst[text.len()] = 0;
    Ok(())
}
fn record(key: &str, value: &str) -> String {
    let body = format!(" {key}={value}\n");
    let mut n = body.len() + 1;
    loop {
        let next = body.len() + n.to_string().len();
        if next == n {
            return format!("{n}{body}");
        }
        n = next;
    }
}
fn emit(objects: &Objects, job: &Job, write: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let mut tip = [0; 20];
    hex::decode_to_slice(&job.tip, &mut tip).map_err(|_| invalid("archive tip"))?;
    let commit = objects
        .get(&tip)
        .filter(|o| o.kind == "commit")
        .ok_or_else(|| invalid("archive commit"))?;
    let committer = commit
        .bytes
        .split(|b| *b == b'\n')
        .take_while(|l| !l.is_empty())
        .find_map(|l| l.strip_prefix(b"committer "))
        .ok_or_else(|| invalid("archive timestamp"))?;
    // Strict fsck permits ASCII whitespace before a positive timestamp. Read
    // the date after the identity delimiter, not from normalized space tokens:
    // retained signed commits need not have commit-tree's canonical spacing.
    let date = committer
        .iter()
        .rposition(|b| *b == b'>')
        .map(|i| committer[i + 1..].trim_ascii_start())
        .ok_or_else(|| invalid("archive timestamp"))?;
    let digits = date.iter().take_while(|b| b.is_ascii_digit()).count();
    let time = std::str::from_utf8(&date[..digits])
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| invalid("archive timestamp"))?;
    let mut out = Stream {
        write,
        size: 0,
        limit: job.limits.expanded_bytes,
    };
    let mut global = record("comment", &job.tip);
    if time > OCTAL_MAX {
        global.push_str(&record("mtime", &time.to_string()));
    }
    out.header(
        b"pax_global_header",
        b"",
        0o666,
        global.len() as u64,
        time,
        b'g',
    )?;
    out.payload(global.as_bytes())?;
    let (root, _) = tree::commit(commit)?;
    let mut nonempty = std::collections::BTreeMap::new();
    contains_file(objects, root, 0, &mut nonempty)?;
    walk(objects, root, "", 0, time, &nonempty, &mut out)?;
    // Two end-of-archive blocks followed by complete 20-block record padding.
    let end = out
        .size
        .checked_add(1024)
        .ok_or_else(|| resource("archive bytes"))?;
    let final_size = end
        .div_ceil(10240)
        .checked_mul(10240)
        .ok_or_else(|| resource("archive bytes"))?;
    out.zeros((final_size - out.size) as usize)
}
fn walk<F: FnMut(&[u8]) -> Result<()>>(
    objects: &Objects,
    id: [u8; 20],
    prefix: &str,
    depth: usize,
    time: u64,
    nonempty: &std::collections::BTreeMap<[u8; 20], bool>,
    out: &mut Stream<F>,
) -> Result<()> {
    if depth >= 128 {
        return Err(resource("tree depth"));
    }
    let object = objects
        .get(&id)
        .filter(|o| o.kind == "tree")
        .ok_or_else(|| invalid("archive tree"))?;
    for entry in tree::entries(object)? {
        let mut path = format!("{prefix}{}", entry.name);
        if path.len() > 4096 {
            return Err(resource("tree path length"));
        }
        if entry.tree {
            if !nonempty.get(&entry.oid).copied().unwrap_or(false) {
                continue;
            }
            path.push('/');
            out.entry(&path, &entry.oid, 0o775, time, b'5', b"")?;
            walk(objects, entry.oid, &path, depth + 1, time, nonempty, out)?;
        } else {
            let blob = objects
                .get(&entry.oid)
                .filter(|o| o.kind == "blob")
                .ok_or_else(|| invalid("archive blob"))?;
            out.entry(
                &path,
                &entry.oid,
                if entry.executable { 0o775 } else { 0o664 },
                time,
                b'0',
                &blob.bytes,
            )?;
        }
    }
    Ok(())
}
fn contains_file(
    objects: &Objects,
    id: [u8; 20],
    depth: usize,
    memo: &mut std::collections::BTreeMap<[u8; 20], bool>,
) -> Result<bool> {
    if depth >= 128 {
        return Err(resource("tree depth"));
    }
    if let Some(value) = memo.get(&id) {
        return Ok(*value);
    }
    let object = objects
        .get(&id)
        .filter(|o| o.kind == "tree")
        .ok_or_else(|| invalid("archive tree"))?;
    let mut found = false;
    for entry in tree::entries(object)? {
        // Do not short-circuit: every subtree needs a memoized disposition.
        found |= if entry.tree {
            contains_file(objects, entry.oid, depth + 1, memo)?
        } else {
            true
        };
    }
    memo.insert(id, found);
    Ok(found)
}
pub(super) fn verify(objects: &Objects, job: &Job) -> Result<()> {
    let mut hash = Sha256::new();
    emit(objects, job, |bytes| {
        hash.update(bytes);
        Ok(())
    })?;
    if hex::encode(hash.finalize()) != job.archive {
        return Err(invalid("archive digest"));
    }
    Ok(())
}

#[cfg(test)]
#[path = "archive_tests.rs"]
mod tests;
