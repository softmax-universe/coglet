//! Caller-owned logical-time forgetting, a partial implementation of idea #382.
//!
//! Times are finite nonnegative memory-days supplied by the caller (including any
//! forgetfulness scaling). No clock, storage, recall policy, or deletion is involved.
//! Reads do not mark a record used. Only `record_use` reinforces stability.
//!
//! ```
//! use coglet_surface_rust::retention_decay::{RetentionTable, Kind};
//! let mut memories = RetentionTable::new(8)?;
//! memories.insert("episode", "Text stays unchanged.", Kind::Episode, 1.0, 0.0, false)?;
//! let faded = memories.retention("episode", 10.0)?;
//! assert!((faded - 0.547).abs() < 0.001);
//! memories.record_use("episode", 10.0)?;
//! assert!(memories.retention("episode", 20.0)? > faded);
//! // Sweep is a bounded, read-only proposal, not an eviction operation.
//! let page = memories.sweep(10_000.0, None, 8)?;
//! assert_eq!(page.ids, vec!["episode"]);
//! assert_eq!(memories.get("episode").unwrap().text, "Text stays unchanged.");
//! # Ok::<(), coglet_surface_rust::retention_decay::Error>(())
//! ```

use std::collections::BTreeMap;
use std::ops::Bound::{Excluded, Unbounded};
use std::{error, fmt};

pub const MAX_RECORDS: usize = 4096;
pub const MAX_ID_BYTES: usize = 128;
pub const MAX_TEXT_BYTES: usize = 8192;
pub const FADED_THRESHOLD: f64 = 0.25;
const DECAY: f64 = 19.0 / 81.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Episode,
    Fact,
}

/// Detached caller data; modifying a clone cannot change the table.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub id: String,
    pub text: String,
    pub stability: f64,
    pub last_use: f64,
    pub pinned: bool,
}

/// Every refusal leaves the table unchanged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidWeight,
    InvalidStability,
    InvalidTime,
    TimeReversed,
    InvalidCapacity,
    InvalidId,
    TextTooLarge,
    DuplicateId,
    Capacity,
    UnknownId,
    InvalidSweepLimit,
    Overflow,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "retention decay: {self:?}")
    }
}
impl error::Error for Error {}

fn time(value: f64) -> Result<(), Error> {
    if !value.is_finite() || value < 0.0 {
        return Err(Error::InvalidTime);
    }
    Ok(())
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID_BYTES && !id.chars().any(char::is_control)
}

/// `(1 + 19/81 * elapsed/stability)^-0.5`. Pinning returns one, but
/// does not bypass validation. Backward time and nonfinite arithmetic are refused.
/// Results are deterministic for replay with the same inputs on the same platform;
/// no cross-platform bitwise floating-point promise is made.
pub fn retention(now: f64, last_use: f64, stability: f64, pinned: bool) -> Result<f64, Error> {
    time(now)?;
    time(last_use)?;
    if !stability.is_finite() || stability <= 0.0 {
        return Err(Error::InvalidStability);
    }
    if now < last_use {
        return Err(Error::TimeReversed);
    }
    if pinned {
        return Ok(1.0);
    }
    // Divide first to preserve subnormal elapsed/stability ratios. If that
    // overflows, scale elapsed first: DECAY < 1 can bring the ratio into range.
    let elapsed = now - last_use;
    let ratio = elapsed / stability;
    let scaled = if ratio.is_finite() {
        ratio * DECAY
    } else {
        (elapsed * DECAY) / stability
    };
    let base = 1.0 + scaled;
    if !base.is_finite() {
        return Err(Error::Overflow);
    }
    Ok(1.0 / base.sqrt())
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SweepPage {
    /// Faded IDs in ascending byte-lexicographic order, strictly below 0.25.
    pub ids: Vec<String>,
    /// Last examined ID if more rows remain. Pass it as `after` to continue.
    /// Continuations are stateless; callers must hold the table/time fixed for
    /// a stable multi-page sweep. A cursor need not name an existing row.
    pub next_after: Option<String>,
    pub examined: usize,
}

/// A finite in-memory table, not a persistence or runtime service.
///
/// IDs and text are preserved byte-for-byte without normalization. Capacity is
/// inclusive and in 1..=MAX_RECORDS; text/ID byte bounds are inclusive. There is
/// no implicit use, removal, merge, or eviction. Each record's last-use time is
/// independent; queries must be at or after that record's last use. Repeated use
/// at the same time is allowed and has no extra reinforcement. Snapshot and sweep
/// ordering is by ID, never insertion/hash order. All fallible arithmetic and
/// validation precede mutation (allocation failure is not a recoverable error).
#[derive(Clone, Debug, PartialEq)]
pub struct RetentionTable {
    capacity: usize,
    rows: BTreeMap<String, Record>,
}

impl RetentionTable {
    pub fn new(capacity: usize) -> Result<Self, Error> {
        if capacity == 0 || capacity > MAX_RECORDS {
            return Err(Error::InvalidCapacity);
        }
        Ok(Self {
            capacity,
            rows: BTreeMap::new(),
        })
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Immutable view; no caller can inject unchecked stability/time into the table.
    pub fn get(&self, id: &str) -> Option<&Record> {
        self.rows.get(id)
    }

    pub fn snapshot(&self) -> Vec<Record> {
        self.rows.values().cloned().collect()
    }

    pub fn insert(
        &mut self,
        id: &str,
        text: &str,
        kind: Kind,
        weight: f64,
        now: f64,
        pinned: bool,
    ) -> Result<(), Error> {
        if !valid_id(id) {
            return Err(Error::InvalidId);
        }
        if text.len() > MAX_TEXT_BYTES {
            return Err(Error::TextTooLarge);
        }
        if !weight.is_finite() || weight <= 0.0 {
            return Err(Error::InvalidWeight);
        }
        time(now)?;
        let stability = weight
            * match kind {
                Kind::Episode => 1.0,
                Kind::Fact => 4.0,
            };
        if !stability.is_finite() {
            return Err(Error::Overflow);
        }
        if self.rows.contains_key(id) {
            return Err(Error::DuplicateId);
        }
        if self.rows.len() == self.capacity {
            return Err(Error::Capacity);
        }
        self.rows.insert(
            id.into(),
            Record {
                id: id.into(),
                text: text.into(),
                stability,
                last_use: now,
                pinned,
            },
        );
        Ok(())
    }

    pub fn retention(&self, id: &str, now: f64) -> Result<f64, Error> {
        let row = self.rows.get(id).ok_or(Error::UnknownId)?;
        retention(now, row.last_use, row.stability, row.pinned)
    }

    /// Explicit use reinforces by `1 + 15 * (1 - retention)` and resets last use.
    /// Pinned use advances time but has factor one. No record text is rewritten.
    pub fn record_use(&mut self, id: &str, now: f64) -> Result<(), Error> {
        let row = self.rows.get(id).ok_or(Error::UnknownId)?;
        let r = retention(now, row.last_use, row.stability, row.pinned)?;
        let stability = row.stability * (1.0 + 15.0 * (1.0 - r));
        if !stability.is_finite() {
            return Err(Error::Overflow);
        }
        let row = self.rows.get_mut(id).expect("validated row exists");
        row.stability = stability;
        row.last_use = now;
        Ok(())
    }

    /// Examine at most `limit` rows (1..=capacity), returning at most that many
    /// IDs, without deleting anything. A constant one-row lookahead determines
    /// exhaustion. No retention is evaluated for rows outside this page. An
    /// invalid time, cursor, or scanned row returns no partial page.
    pub fn sweep(&self, now: f64, after: Option<&str>, limit: usize) -> Result<SweepPage, Error> {
        time(now)?;
        if after.is_some_and(|id| !valid_id(id)) {
            return Err(Error::InvalidId);
        }
        if limit == 0 || limit > self.capacity {
            return Err(Error::InvalidSweepLimit);
        }
        let start = after.map_or(Unbounded, Excluded);
        let mut iter = self.rows.range::<str, _>((start, Unbounded)).peekable();
        let mut ids = Vec::new();
        let mut examined = 0;
        let mut last = None;
        for (id, row) in iter.by_ref().take(limit) {
            if retention(now, row.last_use, row.stability, row.pinned)? < FADED_THRESHOLD {
                ids.push(id.clone());
            }
            examined += 1;
            last = Some(id.clone());
        }
        Ok(SweepPage {
            ids,
            examined,
            next_after: if iter.peek().is_some() { last } else { None },
        })
    }
}
