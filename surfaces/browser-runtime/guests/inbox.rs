//! Reads what became of a coglet's actions in `/data/inbox.jsonl`, each once.
//!
//! With `forget_read_answers` in the manifest, Cogora drops rows that were read and numbers the
//! rest from zero, so a number alone does not say which row is meant.
use coglet_guest_rust::{Context, Host, HostError};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const INBOX: &str = "/data/inbox.jsonl";
const CURSOR: &str = "/data/inbox.cursor.json";
const CHUNK: usize = 64 * 1024;
/// What is read at the end of an inbox from before there was a cursor. Rows that were not read
/// yet are there, and the rest can be long.
const TAIL: u64 = 256 * 1024;

/// Where the last row that was read starts, and its id.
#[derive(Default, Deserialize, Serialize)]
struct Cursor {
    start: u64,
    id: String,
}

pub fn json_file<T: for<'a> Deserialize<'a> + Default, H: Host>(
    ctx: &mut Context<'_, H>,
    path: &str,
) -> Result<T, HostError> {
    let bytes = ctx.read_file(path)?.unwrap_or_default();
    Ok(serde_json::from_slice(&bytes).unwrap_or_default())
}

/// The new outcomes of the actions `wanted`. Other rows count as read, and cost little.
pub fn news<H: Host>(ctx: &mut Context<'_, H>, wanted: &[String]) -> Result<Vec<Value>, HostError> {
    let at: Option<Cursor> = json_file(ctx, CURSOR)?;
    let first = at.is_none();
    let mut at = at.unwrap_or_default();
    if first {
        at.start = size(ctx)?.saturating_sub(TAIL);
    }
    let mut bytes = read(ctx, at.start)?;
    if first && at.start > 0 {
        // It begins in the middle of a row.
        let cut = bytes.iter().position(|b| *b == b'\n');
        let cut = cut.map_or(bytes.len(), |cut| cut + 1);
        bytes.drain(..cut);
        at.start += cut as u64;
    } else if !at.id.is_empty() {
        let end = bytes.iter().position(|b| *b == b'\n').map(|end| end + 1);
        match end.filter(|end| row(&bytes[..*end])["id"] == *at.id) {
            Some(end) => {
                bytes.drain(..end);
                at.start += end as u64;
            }
            None => {
                at.start = 0;
                bytes = read(ctx, 0)?;
            }
        }
    }
    let (mut found, mut last) = (Vec::new(), None);
    let mut start = at.start;
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        if !line.ends_with(b"\n") {
            break;
        }
        // Reading a row as JSON costs far more than looking for an id in it.
        if has(line, wanted) {
            let outcome = row(line)["event"]["payload"].take();
            if wanted.iter().any(|id| outcome["id"] == **id) {
                found.push(outcome);
            }
        }
        last = Some((start, line));
        start += line.len() as u64;
    }
    if let Some((start, line)) = last {
        let id = row(line)["id"].as_str().unwrap_or_default().to_owned();
        let bytes =
            serde_json::to_vec(&Cursor { start, id }).map_err(|_| HostError::InvalidArgument)?;
        ctx.write_file(CURSOR, &bytes)?;
    }
    Ok(found)
}

fn row(line: &[u8]) -> Value {
    serde_json::from_slice(line).unwrap_or_default()
}

/// Goes through the row once, however many are wanted.
fn has(line: &[u8], wanted: &[String]) -> bool {
    const ID: &[u8] = br#""id":""#;
    let mut ids = line.windows(ID.len()).enumerate();
    !wanted.is_empty()
        && ids.any(|(at, part)| {
            let value = &line[at + ID.len()..];
            part == ID && wanted.iter().any(|id| value.starts_with(id.as_bytes()))
        })
}

fn read<H: Host>(ctx: &mut Context<'_, H>, start: u64) -> Result<Vec<u8>, HostError> {
    let mut bytes = Vec::new();
    loop {
        let chunk = ctx.read_file_range(INBOX, start + bytes.len() as u64, CHUNK)?;
        match chunk.filter(|c| !c.is_empty()) {
            Some(chunk) => bytes.extend_from_slice(&chunk),
            None => return Ok(bytes),
        }
    }
}

/// How long the inbox is, without reading it: nothing else in the ABI says so.
fn size<H: Host>(ctx: &mut Context<'_, H>) -> Result<u64, HostError> {
    let mut there = |at: u64| -> Result<bool, HostError> {
        let byte = ctx.read_file_range(INBOX, at, 1)?;
        Ok(byte.is_some_and(|b| !b.is_empty()))
    };
    let (mut low, mut high) = (0, CHUNK as u64);
    while there(high)? {
        low = high;
        high *= 2;
    }
    while low < high {
        let middle = low + (high - low) / 2;
        if there(middle)? {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    Ok(low)
}

#[cfg(test)]
mod tests {
    use super::*;
    use coglet_guest_rust::Operation;
    use serde_json::json;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Disk {
        files: BTreeMap<String, Vec<u8>>,
        read: usize,
    }

    impl Host for Disk {
        fn call(&mut self, _: Operation, _: &[u8]) -> i32 {
            0
        }
        fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
            Ok(self.files.get(path).cloned())
        }
        fn read_file_range(
            &mut self,
            path: &str,
            offset: u64,
            limit: usize,
        ) -> Result<Option<Vec<u8>>, HostError> {
            let Some(bytes) = self.files.get(path) else {
                return Ok(None);
            };
            let from = bytes.len().min(offset as usize);
            let part = &bytes[from..bytes.len().min(from + limit)];
            self.read += part.len();
            Ok(Some(part.to_vec()))
        }
        fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
            self.files.insert(path.into(), bytes.into());
            Ok(())
        }
    }

    impl Disk {
        fn gets(&mut self, rows: std::ops::Range<usize>, pad: usize) {
            let inbox = self.files.entry(INBOX.into()).or_default();
            for n in rows {
                let payload = json!({"id": format!("a{n}."), "text": "x".repeat(pad)});
                let row = json!({"id": format!("r{n}"), "event": {"payload": payload}});
                inbox.extend(format!("{row}\n").bytes());
            }
        }
        fn news(&mut self, wanted: &[&str]) -> Vec<String> {
            let wanted: Vec<_> = wanted.iter().map(|id| (*id).to_owned()).collect();
            let found = news(&mut Context::new(self, 0, 0, 0), &wanted).unwrap();
            let id = |o: &Value| o["id"].as_str().unwrap().to_owned();
            found.iter().map(id).collect()
        }
    }

    #[test]
    fn each_row_is_read_once_also_after_older_ones_are_gone() {
        let mut disk = Disk::default();
        assert!(disk.news(&["a0."]).is_empty());
        disk.gets(0..3, 10);
        assert_eq!(disk.news(&["a0.", "a2.", "a9."]), ["a0.", "a2."]);
        assert!(disk.news(&["a0.", "a2."]).is_empty());
        disk.gets(3..5, 10);
        assert_eq!(disk.news(&["a0.", "a4."]), ["a4."]);
        // Cogora leaves out what was read. What is left can be shorter or longer than before.
        for new in [5..6, 6..40] {
            disk.files.remove(INBOX);
            let last = format!("a{}.", new.end - 1);
            disk.gets(new, 10);
            assert_eq!(disk.news(&[&last]), [last.as_str()]);
        }
    }

    #[test]
    fn a_long_inbox_from_before_costs_little() {
        let mut disk = Disk::default();
        disk.gets(0..2000, 1500);
        assert_eq!(disk.news(&["a3.", "a1998."]), ["a1998."]);
        assert!(disk.read < 300 * 1024, "{}", disk.read);
        disk.read = 0;
        disk.gets(2000..2001, 10);
        assert_eq!(disk.news(&["a2000."]), ["a2000."]);
        assert!(disk.read < 4 * 1024, "{}", disk.read);
    }
}
