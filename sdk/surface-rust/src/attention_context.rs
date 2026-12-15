//! Caller-owned, deterministic two-timescale working attention.
//!
//! No clock, tokenizer, provider, persistence or scheduling is hidden here. Record
//! the initial configuration and every successful `(logical_us, Input)` for replay.
//! Token charges are exact *supplied accounting*, including separators, not a
//! claim about any provider's tokenizer. Prompt bytes concatenate fragments as-is:
//! system, presence, oldest-to-newest notes, then oldest-to-newest recent events.
//!
//! Recent events slide out on capacity/TTL; callers retain their source journal.
//! Notes NEVER expire: a full note tier keeps its oldest note and one pending
//! replacement until the caller attests successful persistence of that oldest
//! note. A queued write, timeout or failed write is not persistence success.
//!
//! ```
//! use coglet_surface_rust::attention_context::*;
//! let f = |text: &str| Fragment { text: text.into(), tokens: 1 };
//! let mut attention = Attention::new(Limits::default(), f("system\n"), f("present\n"))?;
//! attention.apply(0, Input::Event { fragment: f("heard\n"), completed: true })?;
//! let Output::Summarize(snapshot) = attention.apply(1, Input::Begin)? else { unreachable!() };
//! // Run a caller-scheduled summarizer on snapshot.prompt. Fast events may continue.
//! attention.apply(2, Input::Event { fragment: f("newer\n"), completed: true })?;
//! attention.apply(3, Input::Note { generation: snapshot.generation, fragment: f("goal\n") })?;
//! assert_eq!(attention.prompt().text, "system\npresent\ngoal\nnewer\n");
//! # Ok::<(), Error>(())
//! ```

/// All text must be nonempty UTF-8 (guaranteed by String), at most 8192 bytes,
/// and carry a positive supplied token charge at most 8192.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fragment {
    pub text: String,
    pub tokens: u64,
}
impl Fragment {
    fn validate(&self) -> Result<(), Error> {
        if self.text.is_empty() || self.text.len() > 8192 || !(1..=8192).contains(&self.tokens) {
            return Err(Error::InvalidFragment);
        }
        Ok(())
    }
}

/// Finite hard ceilings, matching the existing fast-loop behavior vectors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// Inclusive age boundary in supplied logical microseconds, 1..=3_600_000_000.
    pub recent_us: u64,
    /// Total recent UTF-8 bytes and supplied tokens, each 1..=32768.
    pub recent_bytes: usize,
    pub recent_tokens: u64,
    /// 1..=256 events; 1..=32 installed notes, plus at most one pending note.
    pub recent_max: usize,
    pub notes_max: usize,
    /// Per-note bytes and tokens, each 1..=2048.
    pub note_bytes: usize,
    pub note_tokens: u64,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            recent_us: 24_000_000,
            recent_bytes: 512,
            recent_tokens: 512,
            recent_max: 24,
            notes_max: 3,
            note_bytes: 64,
            note_tokens: 64,
        }
    }
}
impl Limits {
    fn validate(&self) -> Result<(), Error> {
        if !(1..=3_600_000_000).contains(&self.recent_us)
            || !(1..=32768).contains(&self.recent_bytes)
            || !(1..=32768).contains(&self.recent_tokens)
            || !(1..=256).contains(&self.recent_max)
            || !(1..=32).contains(&self.notes_max)
            || !(1..=2048).contains(&self.note_bytes)
            || !(1..=2048).contains(&self.note_tokens)
        {
            return Err(Error::InvalidLimits);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidLimits,
    InvalidFragment,
    LimitExceeded,
    TimeReversed,
    Busy,
    NoCompletedPrefix,
    StaleGeneration,
    StaleAcknowledgment,
    PersistenceNotSuccessful,
    UnknownEvent,
    CounterExhausted,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub text: String,
    pub tokens: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub generation: u64,
    pub first: u64,
    pub through: u64,
    pub fragment: Fragment,
}
/// Immutable completed-prefix snapshot returned to the caller's summarizer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub generation: u64,
    pub first: u64,
    pub through: u64,
    /// Only completed prefix event fragments, not incomplete or newer events.
    pub prompt: Prompt,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Recent {
    seq: u64,
    at: u64,
    completed: bool,
    fragment: Fragment,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Flight {
    generation: u64,
    first: u64,
    through: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Event {
        fragment: Fragment,
        completed: bool,
    },
    /// Mark a retained event completed without changing its bytes or timestamp.
    Complete {
        seq: u64,
    },
    Presence(Fragment),
    Begin,
    Note {
        generation: u64,
        fragment: Fragment,
    },
    /// Attestation only: this method performs no write and authenticates no peer.
    /// Bind the actual persistence operation to BOTH generation IDs and the exact
    /// eviction() note. Failed attempts leave all state (including time) unchanged.
    Acknowledge {
        evicted_generation: u64,
        replacement_generation: u64,
        persisted: bool,
    },
    Prompt,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    Event { seq: u64 },
    Completed,
    PresenceUpdated,
    Summarize(Snapshot),
    Noted { generation: u64 },
    AwaitingPersistence { generation: u64 },
    Prompt(Prompt),
}

/// Private fields prevent construction of invalid state. Clone supports in-memory
/// checkpoints; deterministic input replay is the persistence interface. No wire
/// format, real memory adapter, or provider integration is implied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attention {
    limits: Limits,
    system: Fragment,
    presence: Fragment,
    now: u64,
    next_seq: u64,
    generation: u64,
    recent: Vec<Recent>,
    notes: Vec<Note>,
    flight: Option<Flight>,
    pending: Option<Note>,
}
impl Attention {
    pub fn new(limits: Limits, system: Fragment, presence: Fragment) -> Result<Self, Error> {
        limits.validate()?;
        system.validate()?;
        presence.validate()?;
        Ok(Self {
            limits,
            system,
            presence,
            now: 0,
            next_seq: 1,
            generation: 0,
            recent: vec![],
            notes: vec![],
            flight: None,
            pending: None,
        })
    }
    pub fn notes(&self) -> &[Note] {
        &self.notes
    }
    pub fn pending(&self) -> Option<&Note> {
        self.pending.as_ref()
    }
    /// The oldest note to persist, available only while a replacement is pending.
    pub fn eviction(&self) -> Option<&Note> {
        self.pending.as_ref().and_then(|_| self.notes.first())
    }
    pub fn recent_sequences(&self) -> Vec<u64> {
        self.recent.iter().map(|e| e.seq).collect()
    }
    /// Pure read at the last accepted logical time. Use Input::Prompt to advance
    /// time/expire raw events. Maximum bytes: 2*8192 + notes_max*note_bytes + recent_bytes.
    pub fn prompt(&self) -> Prompt {
        assemble(
            [&self.system, &self.presence]
                .into_iter()
                .chain(self.notes.iter().map(|n| &n.fragment))
                .chain(self.recent.iter().map(|e| &e.fragment)),
        )
    }
    /// Every Err is atomic, including time, TTL expiry, counters and pending work.
    /// Successful events evict oldest raw events to fit count/bytes/tokens.
    pub fn apply(&mut self, logical_us: u64, input: Input) -> Result<Output, Error> {
        if logical_us < self.now {
            return Err(Error::TimeReversed);
        }
        let mut next = self.clone();
        next.now = logical_us;
        next.recent
            .retain(|e| logical_us - e.at <= next.limits.recent_us);
        let output = next.accept(input)?;
        *self = next;
        Ok(output)
    }
    fn accept(&mut self, input: Input) -> Result<Output, Error> {
        match input {
            Input::Prompt => Ok(Output::Prompt(self.prompt())),
            Input::Presence(fragment) => {
                fragment.validate()?;
                self.presence = fragment;
                Ok(Output::PresenceUpdated)
            }
            Input::Complete { seq } => {
                let event = self
                    .recent
                    .iter_mut()
                    .find(|e| e.seq == seq)
                    .ok_or(Error::UnknownEvent)?;
                event.completed = true;
                Ok(Output::Completed)
            }
            Input::Event {
                fragment,
                completed,
            } => {
                fragment.validate()?;
                if fragment.text.len() > self.limits.recent_bytes
                    || fragment.tokens > self.limits.recent_tokens
                {
                    return Err(Error::LimitExceeded);
                }
                while self.recent.len() >= self.limits.recent_max
                    || self
                        .recent
                        .iter()
                        .map(|e| e.fragment.text.len())
                        .sum::<usize>()
                        + fragment.text.len()
                        > self.limits.recent_bytes
                    || self.recent.iter().map(|e| e.fragment.tokens).sum::<u64>() + fragment.tokens
                        > self.limits.recent_tokens
                {
                    self.recent.remove(0);
                }
                let seq = self.next_seq;
                self.next_seq = seq.checked_add(1).ok_or(Error::CounterExhausted)?;
                self.recent.push(Recent {
                    seq,
                    at: self.now,
                    completed,
                    fragment,
                });
                Ok(Output::Event { seq })
            }
            Input::Begin => {
                if self.flight.is_some() || self.pending.is_some() {
                    return Err(Error::Busy);
                }
                let prefix: Vec<_> = self.recent.iter().take_while(|e| e.completed).collect();
                let first = prefix.first().ok_or(Error::NoCompletedPrefix)?.seq;
                let through = prefix.last().unwrap().seq;
                let prompt = assemble(prefix.iter().map(|e| &e.fragment));
                self.generation = self
                    .generation
                    .checked_add(1)
                    .ok_or(Error::CounterExhausted)?;
                self.flight = Some(Flight {
                    generation: self.generation,
                    first,
                    through,
                });
                Ok(Output::Summarize(Snapshot {
                    generation: self.generation,
                    first,
                    through,
                    prompt,
                }))
            }
            Input::Note {
                generation,
                fragment,
            } => {
                let flight = self
                    .flight
                    .as_ref()
                    .filter(|f| f.generation == generation)
                    .ok_or(Error::StaleGeneration)?;
                fragment.validate()?;
                if fragment.text.len() > self.limits.note_bytes
                    || fragment.tokens > self.limits.note_tokens
                {
                    return Err(Error::LimitExceeded);
                }
                let note = Note {
                    generation,
                    first: flight.first,
                    through: flight.through,
                    fragment,
                };
                self.flight = None;
                if self.notes.len() == self.limits.notes_max {
                    self.pending = Some(note);
                    Ok(Output::AwaitingPersistence { generation })
                } else {
                    self.install(note);
                    Ok(Output::Noted { generation })
                }
            }
            Input::Acknowledge {
                evicted_generation,
                replacement_generation,
                persisted,
            } => {
                if self.eviction().map(|n| n.generation) != Some(evicted_generation)
                    || self.pending.as_ref().map(|n| n.generation) != Some(replacement_generation)
                {
                    return Err(Error::StaleAcknowledgment);
                }
                if !persisted {
                    return Err(Error::PersistenceNotSuccessful);
                }
                let note = self.pending.take().unwrap();
                self.notes.remove(0);
                self.install(note);
                Ok(Output::Noted {
                    generation: replacement_generation,
                })
            }
        }
    }
    fn install(&mut self, note: Note) {
        self.recent
            .retain(|e| e.seq < note.first || e.seq > note.through);
        self.notes.push(note);
    }
}
fn assemble<'a>(fragments: impl Iterator<Item = &'a Fragment>) -> Prompt {
    let mut prompt = Prompt {
        text: String::new(),
        tokens: 0,
    };
    for fragment in fragments {
        prompt.text.push_str(&fragment.text);
        prompt.tokens += fragment.tokens;
    }
    prompt
}
