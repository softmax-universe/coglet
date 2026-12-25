//! Append-only record rows of which only the newest has to stay in memory.
//! `Exact` does the same for the exact bytes of ABI 0.2 database records.
//!
//! A long-lived service appends a record per step for as long as it runs. Rows
//! bound to a `Spill` move to a scratch file when the next one is appended and
//! are read back on demand. The file is unlinked as soon as it exists and only
//! this process reads it: the WAL stays the sole durable copy, so its format,
//! replay and recovery do not depend on it.
//!
//! Without a `Spill` (no WAL, read-only inspection, no Unix) rows stay in
//! memory. So does a row that cannot be written, e.g. on a full disk. Reading
//! a written row back cannot fail short of a disk fault, which panics.
use super::{Snapshots, Tree};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

type Data = (Value, Snapshots);
/// Offset and length in the scratch file.
type Span = (u64, u32);
type Index = [Option<BTreeMap<String, Span>>; 2];
/// The files read back for one record, by where they are written.
type Files = BTreeMap<Span, Arc<Value>>;

/// A written row: its head, then the index of its two snapshots.
#[derive(Clone, Copy)]
struct Stored {
    offset: u64,
    head: u32,
    index: u32,
}

#[derive(Clone)]
enum Row {
    Memory(Arc<Data>),
    Disk(Stored),
}

/// Cloning copies row handles, never record payloads.
#[derive(Clone, Default)]
pub(crate) struct Rows {
    rows: Arc<Vec<Row>>,
    spill: Option<Arc<Spill>>,
}

impl Rows {
    /// Rows that spill into the directory of the WAL at `path`.
    pub(crate) fn beside(path: &Path) -> Self {
        Self {
            rows: Default::default(),
            spill: Some(Arc::new(Spill::beside(path))),
        }
    }

    pub(crate) fn spill(&self) -> Option<&Arc<Spill>> {
        self.spill.as_ref()
    }

    /// Bind rows that have no spill yet. Rows already bound keep theirs.
    pub(crate) fn spill_to(&mut self, spill: Option<&Arc<Spill>>) {
        if self.spill.is_some() || spill.is_none() {
            return;
        }
        self.spill = spill.cloned();
        for index in 0..self.len().saturating_sub(1) {
            self.evict(index);
        }
    }

    fn evict(&mut self, index: usize) {
        let (Some(spill), Some(Row::Memory(data))) = (&self.spill, self.rows.get(index)) else {
            return;
        };
        if let Some(stored) = spill.write(data) {
            Arc::make_mut(&mut self.rows)[index] = Row::Disk(stored);
        }
    }

    pub(crate) fn push(&mut self, mut record: Value) {
        let basis = match self.rows.last() {
            Some(Row::Memory(data)) => Some(&data.1),
            _ => None,
        };
        let snapshots = Snapshots::take(&mut record, basis);
        if let Some(last) = self.len().checked_sub(1) {
            self.evict(last);
        }
        Arc::make_mut(&mut self.rows).push(Row::Memory(Arc::new((record, snapshots))));
    }

    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }

    /// Row `index` without its `input_files` and `output_files`.
    pub(crate) fn head(&self, index: usize) -> Option<Value> {
        Some(match self.rows.get(index)? {
            Row::Memory(data) => data.0.clone(),
            Row::Disk(stored) => self.disk().head(*stored),
        })
    }

    pub(crate) fn heads(&self) -> impl DoubleEndedIterator<Item = Value> + ExactSizeIterator + '_ {
        (0..self.len()).map(|index| self.head(index).expect("index is in range"))
    }

    /// The exact record that was pushed.
    pub(crate) fn record(&self, index: usize) -> Option<Value> {
        self.restore(index, &mut Files::new())
    }

    /// The records in `range`. A file unchanged from the record before is not
    /// read again.
    pub(crate) fn records(&self, range: Range<usize>) -> impl Iterator<Item = Value> + '_ {
        let mut last = Files::new();
        range.map(move |index| self.restore(index, &mut last).expect("index is in range"))
    }

    fn restore(&self, index: usize, last: &mut Files) -> Option<Value> {
        Some(match self.rows.get(index)? {
            Row::Memory(data) => data.1.restore(&data.0),
            Row::Disk(stored) => {
                let spill = self.disk();
                spill.snapshots(*stored, last).restore(&spill.head(*stored))
            }
        })
    }

    /// The rows from `offset` on, sharing their payloads and spill.
    pub(crate) fn tail(&self, offset: usize) -> Self {
        Self {
            rows: Arc::new(self.rows.iter().skip(offset).cloned().collect()),
            spill: self.spill.clone(),
        }
    }

    /// The file snapshots of the newest row, which is never spilled.
    #[cfg(feature = "private-ownership-foundation")]
    pub(crate) fn last_snapshots(&self) -> Option<&Snapshots> {
        self.memory(self.len().checked_sub(1)?).map(|data| &data.1)
    }

    fn disk(&self) -> &Spill {
        self.spill.as_ref().expect("written rows have a spill")
    }

    #[cfg(any(test, feature = "private-ownership-foundation"))]
    fn memory(&self, index: usize) -> Option<&Data> {
        match self.rows.get(index)? {
            Row::Memory(data) => Some(data),
            Row::Disk(_) => None,
        }
    }

    /// How many rows are still in memory.
    #[cfg(all(test, feature = "native-engine"))]
    pub(crate) fn resident_rows(&self) -> usize {
        (0..self.len()).filter_map(|i| self.resident(i)).count()
    }

    /// Snapshots of row `index`, if it is still in memory.
    #[cfg(test)]
    pub(crate) fn resident(&self, index: usize) -> Option<&Snapshots> {
        self.memory(index).map(|data| &data.1)
    }

    /// File content bytes resident rows hold beyond those already in `seen`.
    #[cfg(test)]
    pub(crate) fn unshared_bytes(&self, seen: &mut Vec<*const Value>) -> usize {
        let resident = (0..self.len()).filter_map(|index| self.resident(index));
        resident.map(|s| s.unshared_bytes(seen)).sum()
    }

    #[cfg(test)]
    pub(crate) fn shares(&self, index: usize, other: &Self) -> bool {
        match (&self.rows[index], &other.rows[index]) {
            (Row::Memory(a), Row::Memory(b)) => Arc::ptr_eq(a, b),
            (Row::Disk(a), Row::Disk(b)) => a.offset == b.offset,
            _ => false,
        }
    }
}

/// The exact bytes of the records that have their own (ABI 0.2 database
/// records), one entry per record. As with rows, only the newest entry stays
/// in memory once there is a spill. Cloning copies handles, never bytes.
#[derive(Clone, Default)]
pub(crate) struct Exact {
    entries: Arc<Vec<Option<Bytes>>>,
    spill: Option<Arc<Spill>>,
}

#[derive(Clone)]
enum Bytes {
    Memory(Arc<[u8]>),
    Disk(Span),
}

impl Exact {
    pub(crate) fn new(spill: Option<&Arc<Spill>>) -> Self {
        Self {
            entries: Default::default(),
            spill: spill.cloned(),
        }
    }

    pub(crate) fn push(&mut self, bytes: Option<&[u8]>) {
        if let (Some(spill), Some(Some(Bytes::Memory(last)))) = (&self.spill, self.entries.last())
            && let Some(span) = spill.write_exact(last)
        {
            let index = self.entries.len() - 1;
            Arc::make_mut(&mut self.entries)[index] = Some(Bytes::Disk(span));
        }
        Arc::make_mut(&mut self.entries).push(bytes.map(|b| Bytes::Memory(b.into())));
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn get(&self, index: usize) -> Option<Cow<'_, [u8]>> {
        Some(match self.entries.get(index)?.as_ref()? {
            Bytes::Memory(bytes) => Cow::Borrowed(&bytes[..]),
            Bytes::Disk((offset, length)) => {
                let spill = self.spill.as_ref().expect("written bytes have a spill");
                Cow::Owned(spill.read(*offset, *length))
            }
        })
    }
}

/// The scratch file, created when the first row is written.
pub(crate) struct Spill {
    wal: PathBuf,
    disk: Mutex<Disk>,
    #[cfg(test)]
    reads: std::sync::atomic::AtomicU64,
}

#[derive(Default)]
struct Disk {
    file: Option<std::fs::File>,
    end: u64,
    /// Last written version of each file, so unchanged files are written once.
    written: BTreeMap<String, (Arc<Value>, Span)>,
}

impl Spill {
    fn beside(wal: &Path) -> Self {
        Self {
            wal: wal.to_owned(),
            disk: Default::default(),
            #[cfg(test)]
            reads: Default::default(),
        }
    }

    /// Bytes appended to the scratch file so far.
    #[cfg(all(test, feature = "native-engine"))]
    pub(crate) fn written_bytes(&self) -> u64 {
        self.disk.lock().unwrap_or_else(PoisonError::into_inner).end
    }

    /// Reads from the scratch file so far.
    #[cfg(test)]
    pub(crate) fn reads(&self) -> u64 {
        self.reads.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn write(&self, (head, snapshots): &Data) -> Option<Stored> {
        let mut disk = self.disk.lock().unwrap_or_else(PoisonError::into_inner);
        if disk.file.is_none() {
            disk.file = Some(create_unlinked(&self.wal)?);
        }
        let mut index = Index::default();
        for (slot, tree) in snapshots.0.iter().enumerate() {
            if let Some(tree) = tree {
                index[slot] = Some(disk.files(tree)?);
            }
        }
        let trees = &snapshots.0;
        disk.written
            .retain(|path, _| trees.iter().flatten().any(|t| t.contains_key(path)));
        let mut bytes = serde_json::to_vec(head).ok()?;
        let head = u32::try_from(bytes.len()).ok()?;
        serde_json::to_writer(&mut bytes, &index).ok()?;
        let (offset, total) = disk.append(&bytes)?;
        Some(Stored {
            offset,
            head,
            index: total - head,
        })
    }

    fn write_exact(&self, bytes: &[u8]) -> Option<Span> {
        let mut disk = self.disk.lock().unwrap_or_else(PoisonError::into_inner);
        if disk.file.is_none() {
            disk.file = Some(create_unlinked(&self.wal)?);
        }
        disk.append(bytes)
    }

    fn read(&self, offset: u64, length: u32) -> Vec<u8> {
        let disk = self.disk.lock().unwrap_or_else(PoisonError::into_inner);
        #[cfg(test)]
        {
            self.reads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let file = disk.file.as_ref().expect("written rows have a file");
        let mut bytes = vec![0; length as usize];
        read_at(file, &mut bytes, offset).expect("read retained journal row");
        bytes
    }

    fn value<T: serde::de::DeserializeOwned>(&self, (offset, length): Span) -> T {
        serde_json::from_slice(&self.read(offset, length)).expect("decode retained journal row")
    }

    fn head(&self, stored: Stored) -> Value {
        self.value((stored.offset, stored.head))
    }

    fn snapshots(&self, stored: Stored, last: &mut Files) -> Snapshots {
        let index: Index = self.value((stored.offset + u64::from(stored.head), stored.index));
        let mut read = Files::new();
        let snapshots = Snapshots(index.map(|tree| {
            tree.map(|tree| -> Tree {
                let files = tree.into_iter().map(|(path, span)| {
                    let known = read.get(&span).or_else(|| last.get(&span)).cloned();
                    let file = known.unwrap_or_else(|| Arc::new(self.value(span)));
                    read.insert(span, file.clone());
                    (path, file)
                });
                Arc::new(files.collect())
            })
        }));
        *last = read;
        snapshots
    }
}

impl Disk {
    fn files(&mut self, tree: &Tree) -> Option<BTreeMap<String, Span>> {
        let mut spans = BTreeMap::new();
        for (path, file) in tree.iter() {
            // As in `share`, only equal strings are known to be the same bytes.
            let known = self
                .written
                .get(path)
                .filter(|(old, _)| Arc::ptr_eq(old, file) || (file.is_string() && old == file));
            let span = match known {
                Some(&(_, span)) => span,
                None => {
                    let span = self.append(&serde_json::to_vec(file.as_ref()).ok()?)?;
                    self.written.insert(path.clone(), (file.clone(), span));
                    span
                }
            };
            spans.insert(path.clone(), span);
        }
        Some(spans)
    }

    fn append(&mut self, bytes: &[u8]) -> Option<Span> {
        let span = (self.end, u32::try_from(bytes.len()).ok()?);
        write_at(self.file.as_ref()?, bytes, self.end).ok()?;
        self.end += u64::from(span.1);
        Some(span)
    }
}

#[cfg(unix)]
fn create_unlinked(wal: &Path) -> Option<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = format!(".history-{}-{next}", std::process::id());
    let path = wal.parent()?.join(name);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .ok()?;
    std::fs::remove_file(&path).ok()?;
    Some(file)
}
#[cfg(unix)]
fn write_at(file: &std::fs::File, bytes: &[u8], offset: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(file, bytes, offset)
}
#[cfg(unix)]
fn read_at(file: &std::fs::File, bytes: &mut [u8], offset: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, bytes, offset)
}

#[cfg(not(unix))]
fn create_unlinked(_: &Path) -> Option<std::fs::File> {
    None
}
#[cfg(not(unix))]
fn write_at(_: &std::fs::File, _: &[u8], _: u64) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}
#[cfg(not(unix))]
fn read_at(_: &std::fs::File, _: &mut [u8], _: u64) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}
