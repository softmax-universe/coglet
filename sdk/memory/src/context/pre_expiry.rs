//! Caller-owned, opt-in staged prefix compaction. No clocks, provider calls or
//! timeline mutations. Expiry and occupancy are trusted caller observations,
//! not evidence of a cache hit. Persist this controller alongside the caller's
//! prompt state; it does not persist itself or authorize disclosure.
use serde::{Deserialize, Serialize};

use super::{MAX_POLICY_BYTES, MAX_SUMMARY_BYTES, MAX_SUMMARY_CHARS, RenderedTimeline};

/// A finite allocation bound, independent of caller token accounting.
pub const MAX_PREFIX_BYTES: usize = MAX_POLICY_BYTES;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrefixError {
    ClockRegressed,
    Invalid(&'static str),
    Limit(&'static str),
    WrongBinding,
}

/// Token counts (or another consistent unit). Zero capacity and used > capacity
/// are invalid. The controller never estimates tokens from text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Occupancy {
    pub used: u64,
    pub capacity: u64,
}

/// Exact summary input. `cut_bytes` is a UTF-8 boundary in `prefix`; only the
/// bytes before it will be replaced. Generation prevents reusing a completed
/// job even if the resulting prefix happens to equal a prior prefix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrefixBinding {
    generation: u64,
    prefix: String,
    cut_bytes: usize,
}
impl PrefixBinding {
    pub fn prefix(&self) -> &str {
        &self.prefix
    }
    pub fn cut_bytes(&self) -> usize {
        self.cut_bytes
    }
    /// Invalid deserialized job bindings yield `None`, never a slicing panic.
    pub fn input(&self) -> Option<&str> {
        self.prefix.get(..self.cut_bytes)
    }
}

/// Produced elsewhere; no fallback or summarizer is installed by this module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProducedSummary {
    binding: PrefixBinding,
    text: String,
}
impl ProducedSummary {
    pub fn new(binding: PrefixBinding, text: impl Into<String>) -> Result<Self, PrefixError> {
        let result = Self {
            binding,
            text: text.into(),
        };
        result.validate()?;
        Ok(result)
    }
    fn validate(&self) -> Result<(), PrefixError> {
        validate_cut(&self.binding.prefix, self.binding.cut_bytes)?;
        if self.text.trim().is_empty() {
            return Err(PrefixError::Invalid("empty summary"));
        }
        if self.text.len() > MAX_SUMMARY_BYTES || self.text.chars().count() > MAX_SUMMARY_CHARS {
            return Err(PrefixError::Limit("summary"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrefixDecision {
    /// Prefix bytes are unchanged, even when a summary is staged.
    Preserved,
    /// Eligible but no produced summary exists. Caller decides how to proceed;
    /// this does not claim that a ceiling-sized prompt is safe to submit.
    NeedsSummary,
    /// Exactly one staged summary was consumed by this observation.
    Activated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    source_prefix: String,
    prefix: String,
    cut_bytes: usize,
    generation: u64,
    last_ms: u64,
    expires_ms: u64,
    hard_ceiling_bps: u16,
    staged: Option<ProducedSummary>,
}

/// Serializable controller for a single prefix/cut. Constructor and restore
/// validate all bounds. Failed operations leave the entire state unchanged.
///
/// The caller may render with `render_timeline`, construct this from its prefix,
/// and call `apply_to` each turn to retain current facts/hot text. Timeline
/// promotions are independent: explicitly start a new controller for a different
/// source prefix/cut, rather than silently rebinding an in-flight summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "State", into = "State")]
pub struct PrefixController(State);
impl From<PrefixController> for State {
    fn from(value: PrefixController) -> Self {
        value.0
    }
}
impl TryFrom<State> for PrefixController {
    type Error = String;
    fn try_from(state: State) -> Result<Self, Self::Error> {
        let value = Self(state);
        value
            .validate()
            .map_err(|e| format!("invalid prefix controller: {e:?}"))?;
        Ok(value)
    }
}

fn validate_cut(prefix: &str, cut: usize) -> Result<(), PrefixError> {
    if prefix.len() > MAX_PREFIX_BYTES {
        return Err(PrefixError::Limit("prefix"));
    }
    if cut == 0 || !prefix.is_char_boundary(cut) {
        return Err(PrefixError::Invalid("cut"));
    }
    Ok(())
}

impl PrefixController {
    /// `hard_ceiling_bps` is in 1..=10000 (9000 means 90%). Expiry may
    /// already be reached, but time never comes from a wall clock here.
    pub fn new(
        prefix: impl Into<String>,
        cut_bytes: usize,
        now_ms: u64,
        trusted_expires_ms: u64,
        hard_ceiling_bps: u16,
    ) -> Result<Self, PrefixError> {
        let prefix = prefix.into();
        let value = Self(State {
            source_prefix: prefix.clone(),
            prefix,
            cut_bytes,
            generation: 0,
            last_ms: now_ms,
            expires_ms: trusted_expires_ms,
            hard_ceiling_bps,
            staged: None,
        });
        value.validate()?;
        Ok(value)
    }
    fn validate(&self) -> Result<(), PrefixError> {
        // An activated empty suffix is allowed, but prefix itself is never empty.
        validate_cut(&self.0.prefix, self.0.cut_bytes)?;
        if self.0.source_prefix.len() > MAX_PREFIX_BYTES {
            return Err(PrefixError::Limit("source prefix"));
        }
        if self.0.hard_ceiling_bps == 0 || self.0.hard_ceiling_bps > 10000 {
            return Err(PrefixError::Invalid("hard ceiling"));
        }
        if let Some(summary) = &self.0.staged {
            self.validate_summary(summary)?;
        }
        Ok(())
    }
    fn check_clock(&self, now_ms: u64) -> Result<(), PrefixError> {
        if now_ms < self.0.last_ms {
            return Err(PrefixError::ClockRegressed);
        }
        Ok(())
    }
    pub fn prefix(&self) -> &str {
        &self.0.prefix
    }
    pub fn binding(&self) -> PrefixBinding {
        PrefixBinding {
            generation: self.0.generation,
            prefix: self.0.prefix.clone(),
            cut_bytes: self.0.cut_bytes,
        }
    }
    fn validate_summary(&self, summary: &ProducedSummary) -> Result<(), PrefixError> {
        summary.validate()?;
        if summary.binding != self.binding() {
            return Err(PrefixError::WrongBinding);
        }
        let suffix_bytes = self.0.prefix.len() - self.0.cut_bytes;
        if summary.text.len() + suffix_bytes > MAX_PREFIX_BYTES {
            return Err(PrefixError::Limit("compacted prefix"));
        }
        if self.0.generation == u64::MAX {
            return Err(PrefixError::Limit("generation"));
        }
        Ok(())
    }
    /// Stage only: even an expired prefix is not changed until `observe`.
    /// A second job is refused instead of silently replacing staged work.
    pub fn stage(&mut self, now_ms: u64, summary: ProducedSummary) -> Result<(), PrefixError> {
        self.check_clock(now_ms)?;
        self.validate_summary(&summary)?;
        if self.0.staged.is_some() {
            return Err(PrefixError::Invalid("already staged"));
        }
        self.0.staged = Some(summary);
        self.0.last_ms = now_ms;
        Ok(())
    }
    /// Record a caller-trusted cache lifetime without changing prefix bytes or
    /// dropping staged work. This does not send a keepalive or infer reuse.
    pub fn set_expiry(&mut self, now_ms: u64, trusted_expires_ms: u64) -> Result<(), PrefixError> {
        self.check_clock(now_ms)?;
        self.0.expires_ms = trusted_expires_ms;
        self.0.last_ms = now_ms;
        Ok(())
    }
    /// At expiry (`now >= expires`) OR ceiling (`used/capacity >= bps/10000`),
    /// atomically replace exactly the bound cut and consume the staged summary.
    /// Repeated observations cannot activate the same job twice.
    pub fn observe(
        &mut self,
        now_ms: u64,
        occupancy: Occupancy,
    ) -> Result<PrefixDecision, PrefixError> {
        self.check_clock(now_ms)?;
        if occupancy.capacity == 0 || occupancy.used > occupancy.capacity {
            return Err(PrefixError::Invalid("occupancy"));
        }
        let eligible = now_ms >= self.0.expires_ms
            || u128::from(occupancy.used) * 10000
                >= u128::from(occupancy.capacity) * u128::from(self.0.hard_ceiling_bps);
        let decision = if !eligible {
            PrefixDecision::Preserved
        } else if let Some(summary) = self.0.staged.take() {
            // All sizes and the generation were checked before staging/restore.
            self.0.prefix = format!("{}{}", summary.text, &self.0.prefix[self.0.cut_bytes..]);
            self.0.cut_bytes = summary.text.len();
            self.0.generation += 1;
            PrefixDecision::Activated
        } else {
            PrefixDecision::NeedsSummary
        };
        self.0.last_ms = now_ms;
        Ok(decision)
    }
    /// Override only a render of the original source prefix. A promotion/fold
    /// changing that source refuses rather than silently hiding new episodes.
    /// Facts and hot-window bytes stay current; start a new controller explicitly
    /// for a new source. No timeline/archive data is changed.
    pub fn apply_to(&self, rendered: &RenderedTimeline) -> Result<RenderedTimeline, PrefixError> {
        if rendered.prefix != self.0.source_prefix {
            return Err(PrefixError::WrongBinding);
        }
        Ok(RenderedTimeline {
            prefix: self.0.prefix.clone(),
            facts: rendered.facts.clone(),
            hot: rendered.hot.clone(),
        })
    }
}
