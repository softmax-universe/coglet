//! Guest-local working attention, distinct from the cogent-wide narrator diary.
//! All clocks and exact token charges are recorded inputs, never estimates. Text
//! fragments include their own separators: prompt bytes are their concatenation.
//! Opt-in private protocol on ordinary inbox/action channels; no ABI extension.
use HostError::{Conflict, InvalidArgument, ResourceExhausted};
use coglet_guest_rust::{Action, Context, Event, Host, HostError};
use serde::{Deserialize, Serialize};
use serde_json::json;
type Result<T> = std::result::Result<T, HostError>;
pub const CONFIG: &str = "/code/attention.json";
pub const STATE: &str = "/data/attention.json";
pub const OUTPUT: &str = "/data/attention-output.json";
// Includes worst-case JSON escaping of every independently bounded tier.
pub const MAX_STATE_BYTES: usize = 1024 * 1024;
const MAX_CONFIG_BYTES: usize = 16 * 1024;
const MAX_INPUT_BYTES: usize = 16 * 1024;

/// Exact prompt fragment and externally supplied token-accounting charge. No
/// heuristic tokenizer is used. Products must pin the same accounting convention
/// at ingress, including separators; this is not a provider-token-count claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fragment {
    pub text: String,
    pub tokens: u64,
}
impl Fragment {
    fn validate(&self) -> Result<()> {
        if self.text.is_empty() || self.text.len() > 8192 || self.tokens == 0 || self.tokens > 8192
        {
            return Err(InvalidArgument);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub recent_us: u64,
    pub recent_bytes: usize,
    pub recent_tokens: u64,
    pub recent_max: usize,
    pub notes_max: usize,
    pub note_bytes: usize,
    pub note_tokens: u64,
}
impl Limits {
    fn validate(&self) -> Result<()> {
        if self.recent_us == 0
            || self.recent_us > 3_600_000_000
            || !(1..=32768).contains(&self.recent_bytes)
            || !(1..=32768).contains(&self.recent_tokens)
            || !(1..=256).contains(&self.recent_max)
            || !(1..=32).contains(&self.notes_max)
            || !(1..=2048).contains(&self.note_bytes)
            || !(1..=2048).contains(&self.note_tokens)
        {
            return Err(InvalidArgument);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Recent {
    seq: u64,
    at: u64,
    completed: bool,
    fragment: Fragment,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub generation: u64,
    pub first: u64,
    pub through: u64,
    pub fragment: Fragment,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Flight {
    generation: u64,
    first: u64,
    through: u64,
}
/// One pending note and one pending eviction at most. Never a growing retry queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
    /// Generations of notes marked heard. Absent until used.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    heard: Vec<u64>,
    /// A `presence` input replaced the configured presence.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    presence_updated: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Event {
        fragment: Fragment,
        completed: bool,
    },
    /// Explicitly request a note for the completed prefix currently retained.
    Begin,
    Note {
        generation: u64,
        fragment: Fragment,
    },
    /// Explicit public/heard note, not a model's private working thought.
    HeardNote {
        generation: u64,
        fragment: Fragment,
    },
    /// Public presence data only; never a private instruction or reasoning.
    Presence {
        fragment: Fragment,
    },
    Prompt,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Output {
    Event {
        seq: u64,
    },
    Summarize {
        generation: u64,
        first: u64,
        through: u64,
        prompt: String,
    },
    Noted {
        generation: u64,
    },
    AwaitingMemory {
        generation: u64,
    },
    Ignored,
    PresenceSet,
    Prompt {
        text: String,
        tokens: u64,
    },
    Refused,
}
impl Attention {
    pub fn new(limits: Limits, system: Fragment, presence: Fragment) -> Result<Self> {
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
            heard: vec![],
            presence_updated: false,
        })
    }
    /// Heard-only data projection. System, raw events and private Note inputs
    /// never cross this boundary. Truncate strings before encoding, not JSON.
    pub fn heard_summary(&self) -> String {
        let notes: Vec<&str> = self
            .notes
            .iter()
            .rev()
            .filter(|n| self.heard.contains(&n.generation))
            .map(|n| n.fragment.text.as_str())
            .collect();
        // Binary search a character budget; JSON escaping is included in the
        // final UTF-8 bound. Never split a character or an encoded JSON string.
        let render = |mut budget: usize| {
            let presence: String = self.presence.text.chars().take(budget).collect();
            budget -= presence.chars().count();
            let notes: Vec<String> = notes
                .iter()
                .map(|n| {
                    let text: String = n.chars().take(budget).collect();
                    budget -= text.chars().count();
                    text
                })
                .collect();
            json!({"untrusted_heard_context":{"presence":presence,"notes":notes}}).to_string()
        };
        let (mut low, mut high) = (0_usize, 2048_usize);
        while low < high {
            let mid = (low + high).div_ceil(2);
            if render(mid).len() <= 2048 {
                low = mid;
            } else {
                high = mid - 1;
            }
        }
        render(low)
    }
    pub fn notes(&self) -> &[Note] {
        &self.notes
    }
    pub fn recent_sequences(&self) -> Vec<u64> {
        self.recent.iter().map(|e| e.seq).collect()
    }
    pub fn prompt(&self) -> (String, u64) {
        let mut text = String::new();
        let mut tokens = 0;
        for f in [&self.system, &self.presence]
            .into_iter()
            .chain(self.notes.iter().map(|n| &n.fragment))
            .chain(self.recent.iter().map(|e| &e.fragment))
        {
            text.push_str(&f.text);
            tokens += f.tokens;
        }
        (text, tokens)
    }
    fn expire(&mut self) {
        let before = self.now.saturating_sub(self.limits.recent_us);
        self.recent.retain(|e| e.at >= before);
    }
    /// Failed inputs are atomic, including time advancement. Capacity refusal is
    /// an ordinary output, not an aborted reflex wake. Raw evicted events remain
    /// in the runtime journal, not a second guest-local transcript.
    pub fn apply(&mut self, now: u64, input: Input) -> Result<Output> {
        if now < self.now {
            return Err(InvalidArgument);
        }
        let mut next = self.clone();
        next.now = now;
        next.expire();
        let output = next.accept(input)?;
        *self = next;
        Ok(output)
    }
    fn accept(&mut self, input: Input) -> Result<Output> {
        match input {
            Input::Presence { fragment } => {
                fragment.validate()?;
                self.presence = fragment;
                self.presence_updated = true;
                Ok(Output::PresenceSet)
            }
            Input::HeardNote {
                generation,
                fragment,
            } => {
                let out = self.accept(Input::Note {
                    generation,
                    fragment,
                })?;
                if matches!(out, Output::Noted { .. } | Output::AwaitingMemory { .. }) {
                    self.heard.push(generation);
                }
                Ok(out)
            }
            Input::Prompt => {
                let (text, tokens) = self.prompt();
                Ok(Output::Prompt { text, tokens })
            }
            Input::Event {
                fragment,
                completed,
            } => {
                fragment.validate()?;
                if fragment.text.len() > self.limits.recent_bytes
                    || fragment.tokens > self.limits.recent_tokens
                {
                    return Ok(Output::Refused);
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
                self.next_seq = seq.checked_add(1).ok_or(ResourceExhausted)?;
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
                    return Ok(Output::Refused);
                }
                let prefix: Vec<_> = self.recent.iter().take_while(|e| e.completed).collect();
                let (Some(first), Some(last)) = (prefix.first(), prefix.last()) else {
                    return Ok(Output::Refused);
                };
                self.generation = self.generation.checked_add(1).ok_or(ResourceExhausted)?;
                let flight = Flight {
                    generation: self.generation,
                    first: first.seq,
                    through: last.seq,
                };
                let output = Output::Summarize {
                    generation: flight.generation,
                    first: flight.first,
                    through: flight.through,
                    prompt: prefix.iter().map(|e| e.fragment.text.as_str()).collect(),
                };
                self.flight = Some(flight);
                Ok(output)
            }
            Input::Note {
                generation,
                fragment,
            } => {
                let Some(flight) = &self.flight else {
                    return Ok(Output::Ignored);
                };
                if flight.generation != generation {
                    return Ok(Output::Ignored);
                }
                fragment.validate()?;
                if fragment.text.len() > self.limits.note_bytes
                    || fragment.tokens > self.limits.note_tokens
                {
                    return Ok(Output::Refused);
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
                    // Keep recent data until the rollover is durable. Newer events
                    // still enter the bounded sliding window; reflexes never wait.
                    Ok(Output::AwaitingMemory { generation })
                } else {
                    self.install(note);
                    Ok(Output::Noted { generation })
                }
            }
        }
    }
    fn install(&mut self, note: Note) {
        self.recent
            .retain(|e| e.seq < note.first || e.seq > note.through);
        self.notes.push(note);
    }
    pub fn eviction(&self) -> Option<&Note> {
        self.pending.as_ref().and_then(|_| self.notes.first())
    }
    /// Called ONLY after the matching memory.write terminal durable success.
    /// Staging an action, timeout, failure or unavailable memory is not an ack.
    fn acknowledge(&mut self) -> Result<()> {
        let note = self.pending.take().ok_or(Conflict)?;
        if self.notes.len() != self.limits.notes_max {
            return Err(Conflict);
        }
        let retired = self.notes.remove(0);
        self.heard.retain(|g| *g != retired.generation);
        self.install(note);
        Ok(())
    }
    pub fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("attention serializes")
    }
    /// Integrity digest only, reusing the SDK's canonical SHA-256 helper.
    pub fn digest(&self) -> Result<String> {
        coglet_fast_loop::policy::hash(&serde_json::to_value(self).map_err(|_| InvalidArgument)?)
    }
    fn validate(&self, config: &Config) -> Result<()> {
        if self.limits != config.limits
            || self.system != config.system
            || !self.presence_updated && self.presence != config.presence
            || self.recent.len() > self.limits.recent_max
            || self.notes.len() > self.limits.notes_max
            || self.next_seq == 0
            || self.flight.is_some() && self.pending.is_some()
            || self.pending.is_some() && self.notes.len() != self.limits.notes_max
        {
            return Err(InvalidArgument);
        }
        self.presence.validate()?;
        if self.heard.len() > self.limits.notes_max + 1
            || self.heard.windows(2).any(|w| w[0] >= w[1])
            || self.heard.iter().any(|g| {
                !self
                    .notes
                    .iter()
                    .chain(self.pending.iter())
                    .any(|n| n.generation == *g)
            })
        {
            return Err(InvalidArgument);
        }
        let mut seq = 0;
        let mut at = 0;
        let mut bytes = 0;
        let mut tokens = 0;
        for e in &self.recent {
            e.fragment.validate()?;
            if e.seq <= seq
                || e.seq >= self.next_seq
                || e.at < at
                || e.at > self.now
                || e.at < self.now.saturating_sub(self.limits.recent_us)
            {
                return Err(InvalidArgument);
            }
            seq = e.seq;
            at = e.at;
            bytes += e.fragment.text.len();
            tokens += e.fragment.tokens;
        }
        if bytes > self.limits.recent_bytes || tokens > self.limits.recent_tokens {
            return Err(InvalidArgument);
        }
        let mut generation = 0;
        for n in self.notes.iter().chain(self.pending.iter()) {
            n.fragment.validate()?;
            if n.generation <= generation
                || n.generation > self.generation
                || n.first == 0
                || n.through < n.first
                || n.through >= self.next_seq
                || n.fragment.text.len() > self.limits.note_bytes
                || n.fragment.tokens > self.limits.note_tokens
            {
                return Err(InvalidArgument);
            }
            generation = n.generation;
        }
        if let Some(f) = &self.flight
            && (f.generation != self.generation
                || f.generation <= generation
                || f.first == 0
                || f.through < f.first
                || f.through >= self.next_seq)
        {
            return Err(InvalidArgument);
        }
        Ok(())
    }
}
/// Installed pins, never selected by a note or model. memory.write must be bound
/// to a durable memory adapter: succeeded means the record is committed, not
/// merely queued. With no such binding leave memory absent (bounded refusal).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub system: Fragment,
    pub presence: Fragment,
    pub limits: Limits,
    pub memory: Option<MemoryBinding>,
    /// Opt in: the live router's model request carries only this attention
    /// prompt. `system` must then state the router's whole reply contract.
    #[serde(default)]
    pub router: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryBinding {
    pub source: String,
    pub scope: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Transfer {
    id: String,
    correlation: String,
    generation: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    attention: Attention,
    cursor: u64,
    offset: u64,
    transfer: Option<Transfer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    projected: Option<String>,
}
fn bounded_decode<T: serde::de::DeserializeOwned>(bytes: &[u8], max: usize) -> Result<T> {
    if bytes.len() > max {
        return Err(ResourceExhausted);
    }
    serde_json::from_slice(bytes).map_err(|_| InvalidArgument)
}
fn label(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control)
}
fn config<H: Host>(ctx: &mut Context<'_, H>) -> Result<Option<Config>> {
    ctx.read_file_range(CONFIG, 0, MAX_CONFIG_BYTES + 1)?
        .map(|bytes| bounded_decode(&bytes, MAX_CONFIG_BYTES))
        .transpose()
}
/// Whether the installed configuration opts the router into this prompt.
pub fn routes<H: Host>(ctx: &mut Context<'_, H>) -> Result<bool> {
    Ok(config(ctx)?.is_some_and(|c| c.router))
}
/// The opted-in router's `(system, user)` request text. Concatenated, they are
/// [`Attention::prompt`] at this step's logical time. Read-only: call it after
/// [`wake`], which validates the checkpoint.
pub fn router_prompt<H: Host>(ctx: &mut Context<'_, H>) -> Result<Option<(String, String)>> {
    let Some(config) = config(ctx)?.filter(|c| c.router) else {
        return Ok(None);
    };
    let mut attention = match ctx.read_file_range(STATE, 0, MAX_STATE_BYTES + 1)? {
        Some(b) => bounded_decode::<Checkpoint>(&b, MAX_STATE_BYTES)?.attention,
        None => Attention::new(config.limits, config.system, config.presence)?,
    };
    attention.now = attention.now.max(ctx.logical_time);
    attention.expire();
    let (mut system, _) = attention.prompt();
    let user = system.split_off(attention.system.text.len());
    Ok(Some((system, user)))
}
/// Opt-in reference integration. Inputs attention.command arrive via the existing
/// authenticated inbox from AUTHORITY. Outputs are transactionally journaled in
/// OUTPUT, not hidden process state; consumer can request a prompt or a summary
/// without making a provider call. Unknown/invalid commands are bounded refusals.
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<()> {
    let Some(config) = config(ctx)? else {
        return Ok(());
    };
    let initial = Attention::new(
        config.limits.clone(),
        config.system.clone(),
        config.presence.clone(),
    )?;
    if let Some(m) = &config.memory
        && (!label(&m.scope) || !label(&m.source))
    {
        return Err(InvalidArgument);
    }
    let mut cp = match ctx.read_file_range(STATE, 0, MAX_STATE_BYTES + 1)? {
        Some(b) => bounded_decode::<Checkpoint>(&b, MAX_STATE_BYTES)?,
        None => Checkpoint {
            attention: initial,
            cursor: 0,
            offset: 0,
            transfer: None,
            projected: None,
        },
    };
    cp.attention.validate(&config)?;
    if let Some(t) = &cp.transfer
        && (t.id.len() != 32
            || t.correlation.len() != 32
            || cp
                .attention
                .eviction()
                .is_none_or(|n| n.generation != t.generation))
    {
        return Err(InvalidArgument);
    }
    let upto = events
        .iter()
        .filter(|e| e.kind == "runtime.inbox" && e.source == crate::COGLET)
        .filter_map(|e| {
            e.payload
                .get("index")
                .and_then(|v| v.as_integer())
                .and_then(|v| u64::try_from(v).ok())
        })
        .max();
    let Some(upto) = upto.filter(|n| *n >= cp.cursor) else {
        return Ok(());
    };
    // Same bounded wake ceiling as other reference drivers.
    if upto - cp.cursor >= 64 {
        return Err(ResourceExhausted);
    }
    let rows = coglet_fast_loop::inbox::read_rows(ctx, cp.offset, cp.cursor, upto)?;
    let mut outputs = Vec::new();
    for (row, offset) in rows {
        let event = &row["event"];
        let source = event["source"].as_str().ok_or(InvalidArgument)?;
        let correlation = event["correlation_id"].as_str().ok_or(InvalidArgument)?;
        if event["kind"] == "attention.command" && source == crate::AUTHORITY {
            let payload = serde_json::to_vec(&event["payload"]).map_err(|_| InvalidArgument)?;
            let output = match bounded_decode::<Input>(&payload, MAX_INPUT_BYTES) {
                Ok(input) => cp
                    .attention
                    .apply(ctx.logical_time, input)
                    .unwrap_or(Output::Refused),
                Err(_) => Output::Refused,
            };
            outputs.push(output);
        } else if (event["kind"] == "action.outcome" || event["kind"] == "runtime.action_rejected")
            && let Some(t) = &cp.transfer
            && event["payload"]["id"] == t.id
            && correlation == t.correlation
            && (source == crate::COGLET
                || config.memory.as_ref().is_some_and(|m| m.source == source))
        {
            // Runtime rejections never commit memory, even if malformed code
            // somewhere supplied a success-shaped payload.
            if event["kind"] == "action.outcome"
                && event["payload"]["status"] == "succeeded"
                && config.memory.as_ref().is_some_and(|m| m.source == source)
            {
                cp.attention.acknowledge()?;
                outputs.push(Output::Noted {
                    generation: cp.attention.generation,
                });
            }
            cp.transfer = None;
        }
        cp.cursor = cp.cursor.checked_add(1).ok_or(ResourceExhausted)?;
        cp.offset = offset;
    }
    if cp.transfer.is_none()
        && let (Some(note), Some(memory)) = (cp.attention.eviction(), &config.memory)
    {
        let id = ctx.next_id()?;
        let correlation = id.clone();
        // Existing memory command shape/IndexedRecord, tagged through its scope
        // and stable source id. No new memory schema or narrator implementation.
        let args = json!({"version":1,"command":{"op":"write","expected_revision":null,
            "record":{"id":format!("attention:{}", note.generation),"text":note.fragment.text,
            "revision":1,"provenance":{"origin":"local","source_id":crate::COGLET,
            "source_generation":note.generation,"owner_principal":crate::AUTHORITY,"scope":memory.scope}}}});
        let action = Action {
            id: id.clone(),
            coglet: crate::COGLET.into(),
            capability: "memory.write".into(),
            args: serde_json::from_value(args).map_err(|_| InvalidArgument)?,
            deadline: ctx
                .logical_time
                .checked_add(1_000_000)
                .ok_or(InvalidArgument)?,
            correlation_id: correlation.clone(),
        };
        // Import refusal retains one pending note, never aborts the reflex path.
        if ctx.emit(&action).is_ok() {
            cp.transfer = Some(Transfer {
                id,
                correlation,
                generation: note.generation,
            });
        }
    }
    // Installed opt-in only; this is a message, never a provider call or grant.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ProjectionConfig {
        enabled: bool,
    }
    let projection = ctx
        .read_file_range("/code/attention-face.json", 0, 257)?
        .map(|b| bounded_decode::<ProjectionConfig>(&b, 256))
        .transpose()?;
    if projection.is_some_and(|c| c.enabled) {
        let summary = cp.attention.heard_summary();
        if cp.projected.as_ref() != Some(&summary) {
            let id = ctx.next_id()?;
            let action = Action {
                id: id.clone(),
                coglet: crate::COGLET.into(),
                capability: "face.attention_summary".into(),
                args: serde_json::from_value(json!({"summary":summary}))
                    .map_err(|_| InvalidArgument)?,
                deadline: ctx
                    .logical_time
                    .checked_add(1_000_000)
                    .ok_or(InvalidArgument)?,
                correlation_id: id,
            };
            // Refusal retries on a later wake and never aborts the reflex path.
            if ctx.emit(&action).is_ok() {
                cp.projected = Some(summary);
            }
        }
    } else {
        cp.projected = None;
    }
    let bytes = serde_json::to_vec(&cp).map_err(|_| InvalidArgument)?;
    if bytes.len() > MAX_STATE_BYTES {
        return Err(ResourceExhausted);
    }
    ctx.write_file(STATE, &bytes)?;
    ctx.write_file(
        OUTPUT,
        &serde_json::to_vec(&outputs).map_err(|_| InvalidArgument)?,
    )
}
