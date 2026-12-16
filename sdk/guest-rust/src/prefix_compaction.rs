//! Caller-owned warm-prefix compaction decisions, using explicit logical milliseconds.
//!
//! This opt-in value controller has no Host, clock, provider, persistence, timer,
//! or prompt integration. Expiry and occupancy are caller observations, not
//! proof of cache hits, token counts or savings. A swap changes only this value;
//! the caller must explicitly assemble any prompt and check its submission budget.
//! Semantics follow the surface Rust controller: exact UTF-8 bytes/cut/generation,
//! inclusive expiry OR ceiling, one staged job consumed once, equal times allowed.
//!
//! ```
//! use coglet_guest_rust::prefix_compaction::{Controller, Decision, Occupancy, Summary};
//! let mut c = Controller::new("older|tail", 5, 10, 100, 9000)?;
//! let work = Summary { binding: c.binding(), text: "summary".into() };
//! assert_eq!(work.binding.input()?, "older");
//! c.stage(11, work)?; // Summary was produced elsewhere; staging never swaps.
//! assert_eq!(c.observe(99, Occupancy { used: 89, capacity: 100 })?, Decision::Preserved);
//! assert_eq!(c.prefix(), "older|tail");
//! assert_eq!(c.observe(100, Occupancy { used: 89, capacity: 100 })?, Decision::SwapProposed);
//! assert_eq!(c.prefix(), "summary|tail"); // Only proposed bytes, no prompt was changed.
//! # Ok::<(), coglet_guest_rust::prefix_compaction::Error>(())
//! ```

use serde::{Deserialize, Serialize};

pub const MAX_PREFIX_BYTES: usize = 192 * 1024;
pub const MAX_SUMMARY_BYTES: usize = 16 * 1024;
pub const MAX_SUMMARY_CHARS: usize = 6000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    ClockRegressed,
    Invalid(&'static str),
    Limit(&'static str),
    WrongBinding,
    AlreadyStaged,
}

/// Caller-chosen consistent units; capacity must be positive and used <= capacity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Occupancy {
    pub used: u64,
    pub capacity: u64,
}

/// Exact source bytes, UTF-8 byte cut, and revision of externally produced work.
/// A binding is not authentication or execution authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub generation: u64,
    pub prefix: String,
    pub cut_bytes: usize,
}

impl Binding {
    pub fn input(&self) -> Result<&str, Error> {
        check_cut(&self.prefix, self.cut_bytes)?;
        Ok(&self.prefix[..self.cut_bytes])
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub binding: Binding,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Preserved,
    /// Eligible without staged work. Never permission to submit an oversized prompt.
    NeedsSummary,
    /// Staged work was consumed into the controller's proposed prefix value.
    /// Caller application is explicit; this does not mutate a live prompt.
    SwapProposed,
}

/// Plain restart/replay data, not authenticated storage or historical proof.
/// Callers own encoding/storage and must bound serialized input before decoding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub version: u32,
    pub source_prefix: String,
    pub source_cut_bytes: usize,
    pub prefix: String,
    pub cut_bytes: usize,
    pub generation: u64,
    pub last_ms: u64,
    pub expires_ms: u64,
    pub hard_ceiling_bps: u16,
    pub staged: Option<Summary>,
}

/// Independent caller-owned value. Every refusal preserves all state, including
/// staged work and the logical clock. No other SDK API uses this automatically.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Controller(Snapshot);

fn check_cut(text: &str, cut: usize) -> Result<(), Error> {
    if text.len() > MAX_PREFIX_BYTES {
        return Err(Error::Limit("prefix"));
    }
    if cut == 0 || !text.is_char_boundary(cut) {
        return Err(Error::Invalid("cut"));
    }
    Ok(())
}

fn check_text(text: &str) -> Result<(), Error> {
    if text.trim().is_empty() {
        return Err(Error::Invalid("empty summary"));
    }
    if text.len() > MAX_SUMMARY_BYTES || text.chars().count() > MAX_SUMMARY_CHARS {
        return Err(Error::Limit("summary"));
    }
    Ok(())
}

impl Controller {
    /// Ceiling is 1..=10000 basis points. Expiry may already be reached; no
    /// duration arithmetic or provider cache age is inferred from these inputs.
    pub fn new(
        prefix: impl Into<String>,
        cut_bytes: usize,
        now_ms: u64,
        trusted_expires_ms: u64,
        hard_ceiling_bps: u16,
    ) -> Result<Self, Error> {
        let prefix = prefix.into();
        // Validate before duplicating caller bytes.
        check_cut(&prefix, cut_bytes)?;
        Self::restore(Snapshot {
            version: 1,
            source_prefix: prefix.clone(),
            source_cut_bytes: cut_bytes,
            prefix,
            cut_bytes,
            generation: 0,
            last_ms: now_ms,
            expires_ms: trusted_expires_ms,
            hard_ceiling_bps,
            staged: None,
        })
    }

    /// Validate the entire replay value before returning any controller.
    pub fn restore(s: Snapshot) -> Result<Self, Error> {
        if s.version != 1 {
            return Err(Error::Invalid("version"));
        }
        check_cut(&s.source_prefix, s.source_cut_bytes)?;
        check_cut(&s.prefix, s.cut_bytes)?;
        if !(1..=10000).contains(&s.hard_ceiling_bps) {
            return Err(Error::Invalid("hard ceiling"));
        }
        if s.prefix[s.cut_bytes..] != s.source_prefix[s.source_cut_bytes..]
            || (s.generation == 0
                && (s.prefix != s.source_prefix || s.cut_bytes != s.source_cut_bytes))
        {
            return Err(Error::Invalid("source binding"));
        }
        if s.generation != 0 {
            check_text(&s.prefix[..s.cut_bytes])?;
        }
        let controller = Self(s);
        if let Some(job) = &controller.0.staged {
            controller.check_summary(job)?;
        }
        Ok(controller)
    }

    pub fn snapshot(&self) -> Snapshot {
        self.0.clone()
    }

    /// Exact proposed bytes for explicit caller assembly, not a live prompt.
    pub fn prefix(&self) -> &str {
        &self.0.prefix
    }

    pub fn binding(&self) -> Binding {
        Binding {
            generation: self.0.generation,
            prefix: self.0.prefix.clone(),
            cut_bytes: self.0.cut_bytes,
        }
    }

    fn check_time(&self, now_ms: u64) -> Result<(), Error> {
        if now_ms < self.0.last_ms {
            Err(Error::ClockRegressed)
        } else {
            Ok(())
        }
    }

    fn check_summary(&self, job: &Summary) -> Result<(), Error> {
        job.binding.input()?;
        check_text(&job.text)?;
        if job.binding.generation != self.0.generation
            || job.binding.prefix != self.0.prefix
            || job.binding.cut_bytes != self.0.cut_bytes
        {
            return Err(Error::WrongBinding);
        }
        if job.text.len() + (self.0.prefix.len() - self.0.cut_bytes) > MAX_PREFIX_BYTES {
            return Err(Error::Limit("compacted prefix"));
        }
        if self.0.generation == u64::MAX {
            return Err(Error::Limit("generation"));
        }
        Ok(())
    }

    /// Retain exactly one externally supplied summary; never replace staged work.
    pub fn stage(&mut self, now_ms: u64, job: Summary) -> Result<(), Error> {
        self.check_time(now_ms)?;
        self.check_summary(&job)?;
        if self.0.staged.is_some() {
            return Err(Error::AlreadyStaged);
        }
        self.0.staged = Some(job);
        self.0.last_ms = now_ms;
        Ok(())
    }

    /// Record caller-trusted expiry, including already-cold expiry. No keepalive,
    /// prefix rewrite, automatic refresh or removal of staged work occurs.
    pub fn set_expiry(&mut self, now_ms: u64, trusted_expires_ms: u64) -> Result<(), Error> {
        self.check_time(now_ms)?;
        self.0.expires_ms = trusted_expires_ms;
        self.0.last_ms = now_ms;
        Ok(())
    }

    /// Decide at `now >= expiry` OR `used * 10000 >= capacity * ceiling`.
    /// Full-width products avoid overflow/rounding. A proposal consumes staged
    /// work and advances generation even for byte-identical text. The suffix
    /// after the cut remains byte-exact. No caller prompt is read or written.
    pub fn observe(&mut self, now_ms: u64, occupancy: Occupancy) -> Result<Decision, Error> {
        self.check_time(now_ms)?;
        if occupancy.capacity == 0 || occupancy.used > occupancy.capacity {
            return Err(Error::Invalid("occupancy"));
        }
        let eligible = now_ms >= self.0.expires_ms
            || u128::from(occupancy.used) * 10000
                >= u128::from(occupancy.capacity) * u128::from(self.0.hard_ceiling_bps);
        let decision = if !eligible {
            Decision::Preserved
        } else if let Some(job) = self.0.staged.take() {
            let new_cut = job.text.len();
            self.0.prefix = job.text + &self.0.prefix[self.0.cut_bytes..];
            self.0.cut_bytes = new_cut;
            self.0.generation += 1;
            Decision::SwapProposed
        } else {
            Decision::NeedsSummary
        };
        self.0.last_ms = now_ms;
        Ok(decision)
    }
}
