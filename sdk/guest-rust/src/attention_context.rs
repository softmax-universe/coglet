//! Opt-in, caller-owned two-timescale context; no host calls or implicit prompts.
//!
//! Record the constructor inputs and successful `(logical_us, Operation)` pairs
//! to replay. Text is concatenated verbatim: system, presence, notes, events.
//! Supply separators and their token charges yourself; this is not a tokenizer.
//! Events slide out by age/capacity. An explicitly recorded note clears ALL recent
//! events and returns displaced notes for explicit caller archival. Nothing here
//! writes memory, creates grants, schedules summarization, or defines wire frames.

/// Hard ceiling for one caller fragment (UTF-8 bytes and supplied tokens).
pub const MAX_FRAGMENT: usize = 8192;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fragment {
    pub text: String,
    pub tokens: u64,
}
impl Fragment {
    fn validate(&self) -> Result<(), Error> {
        if self.text.is_empty() || self.text.len() > MAX_FRAGMENT {
            return Err(Error::InvalidFragment);
        }
        if self.tokens == 0 || self.tokens > MAX_FRAGMENT as u64 {
            return Err(Error::InvalidFragment);
        }
        Ok(())
    }
}

/// Every limit is positive and finite. Byte/token totals include all retained
/// fragments in that tier. Prefix fragments each have the MAX_FRAGMENT ceiling.
/// Thus a context is at most 81920 bytes/tokens and contains at most 290 fragments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Inclusive age in logical microseconds; at most one hour.
    pub recent_us: u64,
    /// At most 256 recent events and 32 notes.
    pub recent_count: usize,
    pub note_count: usize,
    /// Each tier's bytes/tokens must be in 1..=32768.
    pub recent_bytes: usize,
    pub recent_tokens: u64,
    pub note_bytes: usize,
    pub note_tokens: u64,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            recent_us: 24_000_000,
            recent_count: 24,
            note_count: 15,
            recent_bytes: 32768,
            recent_tokens: 32768,
            note_bytes: 8192,
            note_tokens: 8192,
        }
    }
}
impl Limits {
    fn validate(&self) -> Result<(), Error> {
        if !(1..=3_600_000_000).contains(&self.recent_us)
            || !(1..=256).contains(&self.recent_count)
            || !(1..=32).contains(&self.note_count)
            || !(1..=32768).contains(&self.recent_bytes)
            || !(1..=32768).contains(&self.note_bytes)
            || !(1..=32768).contains(&self.recent_tokens)
            || !(1..=32768).contains(&self.note_tokens)
        {
            return Err(Error::InvalidLimits);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecentEvent {
    pub id: u64,
    pub at_us: u64,
    pub fragment: Fragment,
}
/// An already-recorded caller note, not a request to a model. The inclusive
/// covered range is metadata only; no hidden journal is consulted or modified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub id: u64,
    pub from_us: u64,
    pub through_us: u64,
    pub fragment: Fragment,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    Event { id: u64, fragment: Fragment },
    Note(Note),
    Presence(Fragment),
    Advance,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Context {
    pub text: String,
    pub tokens: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    /// Oldest first. Caller decides whether/how to archive these notes.
    pub evicted_notes: Vec<Note>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidLimits,
    InvalidFragment,
    InvalidIdentity,
    InvalidRange,
    TimeReversed,
    LimitExceeded,
    Overflow,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}

/// Private validated state, bounded independently of session length. Event IDs
/// and note IDs are separate, positive, strictly increasing u64 sequences supplied
/// by the caller. High-water marks reject duplicates even after eviction/reset;
/// IDs need not be consecutive. Exhausted IDs require a new caller-owned session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttentionContext {
    limits: Limits,
    system: Fragment,
    presence: Fragment,
    now: u64,
    event_id: u64,
    note_id: u64,
    events: Vec<RecentEvent>,
    notes: Vec<Note>,
}
impl AttentionContext {
    /// Borrowed inputs are never consumed or modified, including on refusal.
    pub fn new(limits: &Limits, system: &Fragment, presence: &Fragment) -> Result<Self, Error> {
        limits.validate()?;
        system.validate()?;
        presence.validate()?;
        Ok(Self {
            limits: limits.clone(),
            system: system.clone(),
            presence: presence.clone(),
            now: 0,
            event_id: 0,
            note_id: 0,
            events: Vec::new(),
            notes: Vec::new(),
        })
    }
    pub fn recent(&self) -> &[RecentEvent] {
        &self.events
    }
    pub fn notes(&self) -> &[Note] {
        &self.notes
    }
    pub fn logical_us(&self) -> u64 {
        self.now
    }
    /// Pure read at last accepted time. Advance explicitly to expire idle events.
    pub fn context(&self) -> Context {
        let mut result = Context {
            text: String::new(),
            tokens: 0,
        };
        for fragment in [&self.system, &self.presence]
            .into_iter()
            .chain(self.notes.iter().map(|n| &n.fragment))
            .chain(self.events.iter().map(|e| &e.fragment))
        {
            // Constructor/operation bounds prove <=81920, including on wasm32.
            result.text.push_str(&fragment.text);
            result.tokens += fragment.tokens;
        }
        result
    }
    /// Validate before cloning input or doing tier work. Every refusal preserves
    /// the complete state, including time, TTL expiry and identity high-water marks.
    /// Successful note append clears recent events atomically, even with no eviction.
    pub fn apply(&mut self, logical_us: u64, operation: &Operation) -> Result<Applied, Error> {
        if logical_us < self.now {
            return Err(Error::TimeReversed);
        }
        match operation {
            Operation::Event { id, fragment } => {
                identity(*id, self.event_id)?;
                fits(
                    fragment,
                    self.limits.recent_bytes,
                    self.limits.recent_tokens,
                )?;
            }
            Operation::Note(note) => {
                identity(note.id, self.note_id)?;
                if note.from_us > note.through_us || note.through_us > logical_us {
                    return Err(Error::InvalidRange);
                }
                fits(
                    &note.fragment,
                    self.limits.note_bytes,
                    self.limits.note_tokens,
                )?;
            }
            Operation::Presence(fragment) => fragment.validate()?,
            Operation::Advance => {}
        }
        let mut next = self.clone();
        next.now = logical_us;
        next.events
            .retain(|e| logical_us - e.at_us <= next.limits.recent_us);
        let mut evicted_notes = Vec::new();
        match operation {
            Operation::Event { id, fragment } => {
                while !room(
                    next.events.iter().map(|e| &e.fragment),
                    fragment,
                    next.limits.recent_count,
                    next.limits.recent_bytes,
                    next.limits.recent_tokens,
                )? {
                    next.events.remove(0);
                }
                next.events.push(RecentEvent {
                    id: *id,
                    at_us: logical_us,
                    fragment: fragment.clone(),
                });
                next.event_id = *id;
            }
            Operation::Note(note) => {
                while !room(
                    next.notes.iter().map(|n| &n.fragment),
                    &note.fragment,
                    next.limits.note_count,
                    next.limits.note_bytes,
                    next.limits.note_tokens,
                )? {
                    evicted_notes.push(next.notes.remove(0));
                }
                next.notes.push(note.clone());
                next.note_id = note.id;
                next.events.clear();
            }
            Operation::Presence(fragment) => next.presence = fragment.clone(),
            Operation::Advance => {}
        }
        *self = next;
        Ok(Applied { evicted_notes })
    }
}
fn identity(id: u64, previous: u64) -> Result<(), Error> {
    if id == 0 || id <= previous {
        Err(Error::InvalidIdentity)
    } else {
        Ok(())
    }
}
fn fits(fragment: &Fragment, bytes: usize, tokens: u64) -> Result<(), Error> {
    fragment.validate()?;
    if fragment.text.len() > bytes || fragment.tokens > tokens {
        return Err(Error::LimitExceeded);
    }
    Ok(())
}
fn room<'a>(
    items: impl Iterator<Item = &'a Fragment>,
    incoming: &Fragment,
    count_limit: usize,
    byte_limit: usize,
    token_limit: u64,
) -> Result<bool, Error> {
    let (mut count, mut bytes, mut tokens) = (1usize, incoming.text.len(), incoming.tokens);
    for fragment in items {
        count = count.checked_add(1).ok_or(Error::Overflow)?;
        bytes = bytes
            .checked_add(fragment.text.len())
            .ok_or(Error::Overflow)?;
        tokens = tokens.checked_add(fragment.tokens).ok_or(Error::Overflow)?;
    }
    Ok(count <= count_limit && bytes <= byte_limit && tokens <= token_limit)
}
