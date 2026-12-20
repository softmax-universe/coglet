//! Caller-owned staged prefix compaction; explicit logical time, no provider or clock I/O.
//! Adapted from Memory's `context::pre_expiry`, with restart invariants from the Go port.
//! Cache lifetime/occupancy are caller observations, not evidence of a cache hit.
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

/// Counts in consistent caller-chosen units. No token estimates are made here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Occupancy {
    pub used: u64,
    pub capacity: u64,
}

/// Exact bytes, UTF-8 byte cut and generation of externally produced work.
/// This value is not an authorization or an authenticated history record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub generation: u64,
    pub prefix: String,
    pub cut_bytes: usize,
}
impl Binding {
    /// Refuse malformed bindings rather than slicing at an invalid byte cut.
    pub fn input(&self) -> Result<&str, Error> {
        validate_cut(&self.prefix, self.cut_bytes)?;
        Ok(&self.prefix[..self.cut_bytes])
    }
}

/// Produced elsewhere. Staging validates both text and binding before mutation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub binding: Binding,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Preserved,
    /// Eligible but no job exists. Not permission to submit an oversized prompt.
    NeedsSummary,
    Activated,
}

/// Versioned restart data. Restore validates before constructing a controller.
/// Trusted storage/clock custody remain caller responsibilities: this is not
/// authenticated and cannot prove historical generations or prevent rollback.
/// Decoders should bound input size before allocating untrusted JSON strings.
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

/// Opt-in pure controller for one prefix/cut. Clones are independent.
/// All failed operations leave state unchanged; equal logical times are allowed.
/// Construct a new controller explicitly to bind a different source prefix/cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Controller(Snapshot);

fn validate_cut(prefix: &str, cut: usize) -> Result<(), Error> {
    if prefix.len() > MAX_PREFIX_BYTES {
        return Err(Error::Limit("prefix"));
    }
    if cut == 0 || !prefix.is_char_boundary(cut) {
        return Err(Error::Invalid("cut"));
    }
    Ok(())
}

fn validate_text(text: &str) -> Result<(), Error> {
    if text.trim().is_empty() {
        return Err(Error::Invalid("empty summary"));
    }
    if text.len() > MAX_SUMMARY_BYTES || text.chars().count() > MAX_SUMMARY_CHARS {
        return Err(Error::Limit("summary"));
    }
    Ok(())
}

impl Controller {
    /// Ceiling is 1..=10000 basis points; expiry may already be reached.
    pub fn new(
        prefix: impl Into<String>,
        cut_bytes: usize,
        now_ms: u64,
        trusted_expires_ms: u64,
        hard_ceiling_bps: u16,
    ) -> Result<Self, Error> {
        let prefix = prefix.into();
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

    /// Reject malformed snapshots; the live controller is never partially restored.
    pub fn restore(snapshot: Snapshot) -> Result<Self, Error> {
        let c = Self(snapshot);
        c.validate()?;
        Ok(c)
    }

    fn validate(&self) -> Result<(), Error> {
        let s = &self.0;
        if s.version != 1 {
            return Err(Error::Invalid("version"));
        }
        validate_cut(&s.source_prefix, s.source_cut_bytes)?;
        validate_cut(&s.prefix, s.cut_bytes)?;
        if s.hard_ceiling_bps == 0 || s.hard_ceiling_bps > 10000 {
            return Err(Error::Invalid("hard ceiling"));
        }
        if s.prefix[s.cut_bytes..] != s.source_prefix[s.source_cut_bytes..]
            || (s.generation == 0
                && (s.prefix != s.source_prefix || s.cut_bytes != s.source_cut_bytes))
        {
            return Err(Error::Invalid("source binding"));
        }
        if s.generation > 0 {
            validate_text(&s.prefix[..s.cut_bytes])?;
        }
        if let Some(summary) = &s.staged {
            self.validate_summary(summary)?;
        }
        Ok(())
    }

    pub fn snapshot(&self) -> Snapshot {
        self.0.clone()
    }

    /// Only the managed prefix, for explicit caller assembly with its current tail.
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

    fn check_clock(&self, now_ms: u64) -> Result<(), Error> {
        if now_ms < self.0.last_ms {
            return Err(Error::ClockRegressed);
        }
        Ok(())
    }

    fn validate_summary(&self, summary: &Summary) -> Result<(), Error> {
        summary.binding.input()?;
        validate_text(&summary.text)?;
        if summary.binding != self.binding() {
            return Err(Error::WrongBinding);
        }
        if summary.text.len() + self.0.prefix.len() - self.0.cut_bytes > MAX_PREFIX_BYTES {
            return Err(Error::Limit("compacted prefix"));
        }
        if self.0.generation == u64::MAX {
            return Err(Error::Limit("generation"));
        }
        Ok(())
    }

    /// Stage one job, without rewriting even an already expired prefix.
    /// A second job is refused, never silently replaced.
    pub fn stage(&mut self, now_ms: u64, summary: Summary) -> Result<(), Error> {
        self.check_clock(now_ms)?;
        self.validate_summary(&summary)?;
        if self.0.staged.is_some() {
            return Err(Error::AlreadyStaged);
        }
        self.0.staged = Some(summary);
        self.0.last_ms = now_ms;
        Ok(())
    }

    /// Record caller-trusted lifetime; no keepalive, cache inference or job removal.
    pub fn set_expiry(&mut self, now_ms: u64, trusted_expires_ms: u64) -> Result<(), Error> {
        self.check_clock(now_ms)?;
        self.0.expires_ms = trusted_expires_ms;
        self.0.last_ms = now_ms;
        Ok(())
    }

    /// Activate only at expiry (`now >= expires`) OR the inclusive hard ceiling
    /// (`used * 10000 >= capacity * bps`). Full u128 products avoid rounding/overflow.
    /// Consume the job once and advance generation, even for byte-identical text.
    pub fn observe(&mut self, now_ms: u64, occupancy: Occupancy) -> Result<Decision, Error> {
        self.check_clock(now_ms)?;
        if occupancy.capacity == 0 || occupancy.used > occupancy.capacity {
            return Err(Error::Invalid("occupancy"));
        }
        let eligible = now_ms >= self.0.expires_ms
            || u128::from(occupancy.used) * 10000
                >= u128::from(occupancy.capacity) * u128::from(self.0.hard_ceiling_bps);
        let decision = if !eligible {
            Decision::Preserved
        } else if let Some(summary) = self.0.staged.take() {
            self.0.prefix = format!("{}{}", summary.text, &self.0.prefix[self.0.cut_bytes..]);
            self.0.cut_bytes = summary.text.len();
            self.0.generation += 1;
            Decision::Activated
        } else {
            Decision::NeedsSummary
        };
        self.0.last_ms = now_ms;
        Ok(decision)
    }
}
