//! Recall ranking, power-law forgetting and per-reader views above the memory index.
//!
//! A deterministic guest-SDK layer: it neither changes nor calls the ADR-0048 index
//! (it only reuses the same ASCII term profile) and does no I/O, clock, randomness or
//! model call. Time is **event time** the caller injects (`now_ms`, never wall time);
//! all arithmetic is integer fixed point so every engine reaches the same state digest.
//! Embeddings are adapter results: record them as [`Op::Embed`] and replay needs no
//! model. `known_by` is set by code from who witnessed a record, never by a model.
//! Labels here are not authorization; ADR-0048 custody stays with the embedding layer.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// One memory-day of event time, in milliseconds.
pub const DAY_MS: u64 = 86_400_000;
/// Fixed-point scale for chances and similarities (parts per million).
pub const PPM: u64 = 1_000_000;
pub const MAX_MEMORIES: usize = 2048;
pub const MAX_TEXT_BYTES: usize = 2048;
pub const MAX_ID_BYTES: usize = 128;
pub const MAX_TAGS: usize = 8;
pub const MAX_TAG_BYTES: usize = 128;
pub const MAX_STATE_BYTES: usize = 2048;
pub const MAX_READERS: usize = 64;
pub const MAX_GROUPS: usize = 64;
pub const MAX_NAMES: usize = 4096;
pub const MAX_LAST_SEEN: usize = 4096;
pub const MAX_EMBED_DIM: usize = 64;
pub const MAX_EMBEDDINGS: usize = 4096;
pub const MAX_QUERY_BYTES: usize = 4096;
pub const MAX_HITS: usize = 8;
/// `forget_faded` drops unpinned records whose recall chance is below 25%.
pub const FADED_BELOW_PPM: u64 = 250_000;
/// Stability ceiling (ten memory-years) so repeated use saturates, never overflows.
pub const MAX_STABILITY_MS: u64 = 3650 * DAY_MS;
/// An unbidden recall needs at least two shared terms' worth of score.
pub const UNBIDDEN_MIN_SCORE: u64 = 2000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Limit(&'static str),
    Invalid(&'static str),
    Duplicate,
    Unknown,
    ClockRegressed,
    /// The query names an embedding that was never recorded (replay would diverge).
    NoEmbedding,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Starts with stability 1 memory-day.
    Episode,
    /// Starts with stability 4 memory-days.
    Fact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sharing {
    /// Members recall only what they individually witnessed.
    PerCharacter,
    /// Members recall what any current member witnessed.
    Shared,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    /// Memory-time per event-time, in permille (1000 = 1.0). 0 never forgets.
    pub forgetfulness_permille: u32,
    /// Embedding similarity below this baseline ("memories of nothing in particular")
    /// counts for nothing; the rest is rescaled to 0..1.
    pub baseline_ppm: u32,
    /// Minimum event time before one record may be volunteered again.
    pub cooldown_ms: u64,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            forgetfulness_permille: 1000,
            baseline_ppm: 300_000,
            cooldown_ms: DAY_MS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewMemory {
    pub id: String,
    /// Text may name people as `{id}`; each reader sees itself as "you".
    pub text: String,
    pub tags: Vec<String>,
    pub kind: Kind,
    /// Scales stability, and the recall score, in permille (1000 = 1.0).
    pub weight_permille: u32,
    pub writer: String,
    /// Who witnessed it, set by code. The writer always counts as a witness.
    pub witnesses: Vec<String>,
    pub pinned: bool,
    pub now_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memory {
    pub id: String,
    pub text: String,
    pub tags: BTreeSet<String>,
    pub kind: Kind,
    pub weight_permille: u32,
    pub writer: String,
    pub known_by: BTreeSet<String>,
    pub pinned: bool,
    pub created_ms: u64,
    pub last_used_ms: u64,
    pub stability_ms: u64,
    pub uses: u32,
    pub last_unbidden_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub sharing: Sharing,
    pub members: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Query {
    pub reader: String,
    pub text: String,
    pub tags: Vec<String>,
    /// Key of a recorded query embedding ([`Op::Embed`]); records are keyed by ID.
    pub embedding: Option<String>,
    /// Caller-supplied seed (e.g. the step seed) for the deterministic recall draw.
    pub seed: u64,
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hit {
    pub id: String,
    /// Rendered in the reader's own person.
    pub text: String,
    /// Relevance in milli-terms, times weight (before forgetting).
    pub score: u64,
    pub chance_ppm: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Sweep {
    pub folded: usize,
    pub dropped: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct LastSeen {
    state: String,
    seen_ms: u64,
}

/// A change a reader had not been told about; shown once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diff {
    pub thing: String,
    pub was: String,
    /// `None` when the thing is gone.
    pub now: Option<String>,
}
impl Diff {
    pub fn render(&self) -> String {
        let now = self.now.as_deref().unwrap_or("gone");
        format!(
            "{} was {} when you last saw it. Now it is {}.",
            self.thing, self.was, now
        )
    }
}

/// A replayable journal entry. Applying the same ops from an empty store reaches the
/// same [`Store::digest`], with no embedding adapter present.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Op {
    Remember(NewMemory),
    Embed {
        key: String,
        vector: Vec<i16>,
    },
    Recall {
        query: Query,
        now_ms: u64,
    },
    Unbidden {
        query: Query,
        now_ms: u64,
    },
    ForgetFaded {
        now_ms: u64,
    },
    /// Explicit use outside recall, with the same stability growth.
    Touch {
        id: String,
        now_ms: u64,
    },
    DeclareGroup {
        name: String,
        sharing: Sharing,
    },
    Join {
        group: String,
        member: String,
    },
    Leave {
        group: String,
        member: String,
    },
    SetName {
        reader: String,
        subject: String,
        name: String,
    },
    Look {
        reader: String,
        thing: String,
        now: Option<String>,
        now_ms: u64,
    },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Hits(Vec<Hit>),
    Swept(Sweep),
    /// At most one bounded last-seen change, including disappearance.
    Diff(Option<Diff>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Store {
    config: Config,
    clock_ms: u64,
    memories: BTreeMap<String, Memory>,
    embeddings: BTreeMap<String, Vec<i16>>,
    groups: BTreeMap<String, Group>,
    names: BTreeMap<String, BTreeMap<String, String>>,
    last_seen: BTreeMap<String, BTreeMap<String, LastSeen>>,
}

/// FSRS power-law recall chance `(1 + 19/81 * t / s)^-0.5` in ppm, in exact integers:
/// `sqrt(81 s / (81 s + 19 t))`. `elapsed_ms` is already memory time.
pub fn chance_ppm(elapsed_ms: u64, stability_ms: u64) -> u64 {
    let s = u128::from(stability_ms.max(1));
    let scale = u128::from(PPM) * u128::from(PPM);
    ((81 * s * scale) / (81 * s + 19 * u128::from(elapsed_ms))).isqrt() as u64
}

/// ASCII-alphanumeric lowercase terms (the ADR-0048 term profile).
fn terms(text: &str) -> BTreeSet<String> {
    text.as_bytes()
        .split(|b| !b.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| {
            t.iter()
                .map(|b| char::from(b.to_ascii_lowercase()))
                .collect()
        })
        .collect()
}

fn cosine_ppm(a: &[i16], b: &[i16]) -> i128 {
    if a.is_empty() || a.len() != b.len() {
        return 0;
    }
    let dot: i128 = a
        .iter()
        .zip(b)
        .map(|(x, y)| i128::from(*x) * i128::from(*y))
        .sum();
    let norm = |v: &[i16]| {
        v.iter()
            .map(|x| (i128::from(*x) * i128::from(*x)) as u128)
            .sum::<u128>()
    };
    let scale = u128::from(PPM) * u128::from(PPM);
    let denom = (norm(a) * norm(b) * scale).isqrt() as i128;
    if denom == 0 {
        0
    } else {
        dot * i128::from(PPM) * i128::from(PPM) / denom
    }
}

fn tag_terms(tags: &[String]) -> Result<BTreeSet<String>, Error> {
    if tags.len() > MAX_TAGS || tags.iter().any(|t| t.len() > MAX_TAG_BYTES) {
        return Err(Error::Limit("tags"));
    }
    let terms: BTreeSet<_> = tags.iter().flat_map(|t| terms(t)).collect();
    if terms.len() > MAX_TAGS {
        return Err(Error::Limit("tag terms"));
    }
    Ok(terms)
}

fn fnv1a(parts: &[&[u8]]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in parts.iter().flat_map(|p| p.iter()) {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn check_id(id: &str, what: &'static str) -> Result<(), Error> {
    if id.is_empty() || id.len() > MAX_ID_BYTES || id.chars().any(char::is_control) {
        return Err(Error::Invalid(what));
    }
    Ok(())
}

/// Render `{id}` references in `reader`'s person: itself is "you", others use the name
/// the reader knows them by (else the ID). Text inside double quotes is left alone; a quote
/// preceded by an odd number of backslashes is escaped and neither opens nor closes a quotation.
pub fn render(text: &str, reader: &str, names: Option<&BTreeMap<String, String>>) -> String {
    let (mut out, mut quoted, mut rest, mut slashes) = (String::new(), false, text, 0usize);
    while let Some(c) = rest.chars().next() {
        if c == '"' && slashes % 2 == 0 {
            quoted = !quoted;
        }
        slashes = if c == '\\' { slashes + 1 } else { 0 };
        if c == '{'
            && !quoted
            && let Some(end) = rest.find('}')
        {
            let id = &rest[1..end];
            if !id.is_empty() && !id.contains(['{', '"']) {
                if id == reader {
                    let start =
                        out.is_empty() || [". ", "! ", "? "].iter().any(|s| out.ends_with(s));
                    out.push_str(if start { "You" } else { "you" });
                } else {
                    out.push_str(names.and_then(|n| n.get(id)).map_or(id, String::as_str));
                }
                rest = &rest[end + 1..];
                slashes = 0;
                continue;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

struct Scored {
    id: String,
    score: u64,
    chance: u64,
}

impl Store {
    pub fn new(config: Config) -> Result<Self, Error> {
        if u64::from(config.baseline_ppm) >= PPM || config.forgetfulness_permille > 1_000_000 {
            return Err(Error::Invalid("config"));
        }
        Ok(Self {
            config,
            clock_ms: 0,
            memories: BTreeMap::new(),
            embeddings: BTreeMap::new(),
            groups: BTreeMap::new(),
            names: BTreeMap::new(),
            last_seen: BTreeMap::new(),
        })
    }

    /// State digest (FNV-1a over canonical JSON): replay equality, not a security hash.
    pub fn digest(&self) -> u64 {
        fnv1a(&[&serde_json::to_vec(self).expect("store serializes")])
    }
    pub fn len(&self) -> usize {
        self.memories.len()
    }
    pub fn is_empty(&self) -> bool {
        self.memories.is_empty()
    }
    pub fn get(&self, id: &str) -> Option<&Memory> {
        self.memories.get(id)
    }

    fn advance(&mut self, now_ms: u64) -> Result<(), Error> {
        if now_ms < self.clock_ms {
            return Err(Error::ClockRegressed);
        }
        self.clock_ms = now_ms;
        Ok(())
    }

    fn memory_elapsed(&self, m: &Memory, now_ms: u64) -> u64 {
        let ms = u128::from(now_ms.saturating_sub(m.last_used_ms));
        (ms * u128::from(self.config.forgetfulness_permille) / 1000).min(u128::from(u64::MAX))
            as u64
    }

    /// Recall chance of a record at `now_ms`; pinned records never fade.
    pub fn chance_ppm(&self, id: &str, now_ms: u64) -> Option<u64> {
        let m = self.memories.get(id)?;
        Some(if m.pinned {
            PPM
        } else {
            chance_ppm(self.memory_elapsed(m, now_ms), m.stability_ms)
        })
    }

    /// Apply one journal op. Failed ops leave the store unchanged.
    pub fn apply(&mut self, op: &Op) -> Result<Outcome, Error> {
        let mut next = self.clone();
        let outcome = match op {
            Op::Remember(new) => next.remember(new).map(|()| Outcome::Done),
            Op::Embed { key, vector } => next.record_embedding(key, vector).map(|()| Outcome::Done),
            Op::Recall { query, now_ms } => next.recall(query, *now_ms).map(Outcome::Hits),
            Op::Unbidden { query, now_ms } => next
                .unbidden(query, *now_ms)
                .map(|h| Outcome::Hits(h.into_iter().collect())),
            Op::ForgetFaded { now_ms } => next.forget_faded(*now_ms).map(Outcome::Swept),
            Op::Touch { id, now_ms } => next.touch(id, *now_ms).map(|()| Outcome::Done),
            Op::DeclareGroup { name, sharing } => {
                next.declare_group(name, *sharing).map(|()| Outcome::Done)
            }
            Op::Join { group, member } => next.join(group, member).map(|()| Outcome::Done),
            Op::Leave { group, member } => next.leave(group, member).map(|()| Outcome::Done),
            Op::SetName {
                reader,
                subject,
                name,
            } => next.set_name(reader, subject, name).map(|()| Outcome::Done),
            Op::Look {
                reader,
                thing,
                now,
                now_ms,
            } => next
                .look(reader, thing, now.as_deref(), *now_ms)
                .map(Outcome::Diff),
        }?;
        *self = next;
        Ok(outcome)
    }

    pub fn remember(&mut self, new: &NewMemory) -> Result<(), Error> {
        check_id(&new.id, "id")?;
        check_id(&new.writer, "writer")?;
        if new.text.is_empty() || new.text.len() > MAX_TEXT_BYTES {
            return Err(Error::Invalid("text"));
        }
        if new.weight_permille == 0 || new.weight_permille > 100_000 {
            return Err(Error::Invalid("weight"));
        }
        if new.tags.len() > MAX_TAGS || new.witnesses.len() >= MAX_READERS {
            return Err(Error::Limit("tags or witnesses"));
        }
        if self.memories.contains_key(&new.id) {
            return Err(Error::Duplicate);
        }
        if self.memories.len() >= MAX_MEMORIES {
            return Err(Error::Limit("memories"));
        }
        let mut known_by: BTreeSet<String> = new.witnesses.iter().cloned().collect();
        known_by.insert(new.writer.clone());
        for who in &known_by {
            check_id(who, "witness")?;
        }
        let tags = tag_terms(&new.tags)?;
        self.advance(new.now_ms)?;
        let base_days = match new.kind {
            Kind::Episode => 1u64,
            Kind::Fact => 4u64,
        };
        let stability =
            u128::from(base_days) * u128::from(DAY_MS) * u128::from(new.weight_permille) / 1000;
        self.memories.insert(
            new.id.clone(),
            Memory {
                id: new.id.clone(),
                text: new.text.clone(),
                tags,
                kind: new.kind,
                weight_permille: new.weight_permille,
                writer: new.writer.clone(),
                known_by,
                pinned: new.pinned,
                created_ms: new.now_ms,
                last_used_ms: new.now_ms,
                stability_ms: stability.clamp(1, u128::from(MAX_STABILITY_MS)) as u64,
                uses: 0,
                last_unbidden_ms: None,
            },
        );
        Ok(())
    }

    /// Record an adapter-produced embedding (record ID or query key). This is the only
    /// way embeddings enter the state, so replay never needs the adapter.
    pub fn record_embedding(&mut self, key: &str, vector: &[i16]) -> Result<(), Error> {
        check_id(key, "embedding key")?;
        if vector.is_empty() || vector.len() > MAX_EMBED_DIM {
            return Err(Error::Invalid("embedding dimension"));
        }
        if !self.embeddings.contains_key(key) && self.embeddings.len() >= MAX_EMBEDDINGS {
            return Err(Error::Limit("embeddings"));
        }
        self.embeddings.insert(key.into(), vector.to_vec());
        Ok(())
    }

    /// Mark a record used: stability grows by `1 + 15 * (how far it had faded)`.
    pub fn touch(&mut self, id: &str, now_ms: u64) -> Result<(), Error> {
        let chance = self.chance_ppm(id, now_ms).ok_or(Error::Unknown)?;
        self.advance(now_ms)?;
        let m = self.memories.get_mut(id).ok_or(Error::Unknown)?;
        let faded = u128::from(PPM - chance);
        let grown = u128::from(m.stability_ms) * (u128::from(PPM) + 15 * faded) / u128::from(PPM);
        m.stability_ms = grown.min(u128::from(MAX_STABILITY_MS)) as u64;
        m.last_used_ms = now_ms;
        m.uses = m.uses.saturating_add(1);
        Ok(())
    }

    pub fn declare_group(&mut self, name: &str, sharing: Sharing) -> Result<(), Error> {
        check_id(name, "group")?;
        if !self.groups.contains_key(name) && self.groups.len() >= MAX_GROUPS {
            return Err(Error::Limit("groups"));
        }
        self.groups
            .entry(name.into())
            .or_insert(Group {
                sharing,
                members: BTreeSet::new(),
            })
            .sharing = sharing;
        Ok(())
    }
    pub fn join(&mut self, group: &str, member: &str) -> Result<(), Error> {
        check_id(member, "member")?;
        let g = self.groups.get_mut(group).ok_or(Error::Unknown)?;
        if !g.members.contains(member) && g.members.len() >= MAX_READERS {
            return Err(Error::Limit("members"));
        }
        g.members.insert(member.into());
        Ok(())
    }
    /// Leaving never edits `known_by`: the leaver keeps exactly what it witnessed.
    pub fn leave(&mut self, group: &str, member: &str) -> Result<(), Error> {
        let g = self.groups.get_mut(group).ok_or(Error::Unknown)?;
        g.members.remove(member);
        Ok(())
    }

    /// Name `reader` knows `subject` by when records are rendered for it.
    pub fn set_name(&mut self, reader: &str, subject: &str, name: &str) -> Result<(), Error> {
        check_id(reader, "reader")?;
        check_id(subject, "subject")?;
        check_id(name, "name")?;
        let total: usize = self.names.values().map(BTreeMap::len).sum();
        if total >= MAX_NAMES
            && !self
                .names
                .get(reader)
                .is_some_and(|n| n.contains_key(subject))
        {
            return Err(Error::Limit("names"));
        }
        self.names
            .entry(reader.into())
            .or_default()
            .insert(subject.into(), name.into());
        Ok(())
    }

    /// Does `reader`'s view include `m`? Its own witnessing, or (Shared) a current
    /// fellow member's.
    pub fn readable(&self, m: &Memory, reader: &str) -> bool {
        m.known_by.contains(reader)
            || self.groups.values().any(|g| {
                g.sharing == Sharing::Shared
                    && g.members.contains(reader)
                    && m.known_by.iter().any(|k| g.members.contains(k))
            })
    }

    /// Relevance of `m` to `q` in milli-terms times weight: shared terms (1000 each),
    /// shared tags (2000 each) and embedding similarity above the baseline (up to 3000).
    fn score(
        &self,
        m: &Memory,
        q: &Query,
        words: &BTreeSet<String>,
        tags: &BTreeSet<String>,
    ) -> u64 {
        let overlap = terms(&m.text).intersection(words).count() as u64;
        let tagged = m.tags.intersection(tags).count() as u64;
        let similar = match (
            q.embedding.as_ref().and_then(|k| self.embeddings.get(k)),
            self.embeddings.get(&m.id),
        ) {
            (Some(a), Some(b)) => {
                let base = i128::from(self.config.baseline_ppm);
                ((cosine_ppm(a, b) - base).max(0) * 3000 / (i128::from(PPM) - base)) as u64
            }
            _ => 0,
        };
        (overlap * 1000 + tagged * 2000 + similar) * u64::from(m.weight_permille) / 1000
    }

    fn rank(
        &self,
        q: &Query,
        now_ms: u64,
        floor: u64,
        unbidden: bool,
    ) -> Result<Vec<Scored>, Error> {
        if q.text.len() > MAX_QUERY_BYTES || q.tags.len() > MAX_TAGS {
            return Err(Error::Limit("query"));
        }
        if q.embedding
            .as_ref()
            .is_some_and(|k| !self.embeddings.contains_key(k))
        {
            return Err(Error::NoEmbedding);
        }
        let words = terms(&q.text);
        let tags = tag_terms(&q.tags)?;
        let mut out: Vec<Scored> = self
            .memories
            .values()
            .filter(|m| self.readable(m, &q.reader))
            .filter(|m| {
                !unbidden
                    || m.last_unbidden_ms
                        .is_none_or(|at| now_ms.saturating_sub(at) >= self.config.cooldown_ms)
            })
            .filter_map(|m| {
                let score = self.score(m, q, &words, &tags);
                let chance = self.chance_ppm(&m.id, now_ms)?;
                // Deterministic draw: remembered iff the seeded draw falls under the chance.
                let draw = fnv1a(&[&q.seed.to_le_bytes(), m.id.as_bytes()]) % PPM;
                (score >= floor.max(1) && draw < chance).then(|| Scored {
                    id: m.id.clone(),
                    score,
                    chance,
                })
            })
            .collect();
        out.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.id.cmp(&b.id)));
        Ok(out)
    }

    fn hit(&self, s: &Scored, reader: &str) -> Hit {
        let m = &self.memories[&s.id];
        Hit {
            id: s.id.clone(),
            text: render(&m.text, reader, self.names.get(reader)),
            score: s.score,
            chance_ppm: s.chance,
        }
    }

    /// Top `limit` (at most [`MAX_HITS`]) readable records by weighted relevance score;
    /// each hit counts as a use.
    pub fn recall(&mut self, q: &Query, now_ms: u64) -> Result<Vec<Hit>, Error> {
        let mut ranked = self.rank(q, now_ms, 0, false)?;
        self.advance(now_ms)?;
        ranked.truncate(q.limit.min(MAX_HITS));
        let hits: Vec<Hit> = ranked.iter().map(|s| self.hit(s, &q.reader)).collect();
        for s in &ranked {
            self.touch(&s.id, now_ms)?;
        }
        Ok(hits)
    }

    /// At most one record volunteered for what is perceived (`q.text`): it must match
    /// well, pass the draw, and not have been volunteered within the cooldown.
    pub fn unbidden(&mut self, q: &Query, now_ms: u64) -> Result<Option<Hit>, Error> {
        let ranked = self.rank(q, now_ms, UNBIDDEN_MIN_SCORE, true)?;
        self.advance(now_ms)?;
        let Some(best) = ranked.into_iter().next() else {
            return Ok(None);
        };
        let hit = self.hit(&best, &q.reader);
        self.touch(&best.id, now_ms)?;
        self.memories
            .get_mut(&best.id)
            .ok_or(Error::Unknown)?
            .last_unbidden_ms = Some(now_ms);
        Ok(Some(hit))
    }

    /// Sleep sweep: fold equivalent text/provenance into the newest, then drop unpinned
    /// records that have faded below 25%.
    pub fn forget_faded(&mut self, now_ms: u64) -> Result<Sweep, Error> {
        self.advance(now_ms)?;
        let mut sweep = Sweep::default();
        // Only fold equivalent provenance and metadata: identical text alone
        // must not give leavers another witness's tags or writer attribution.
        let key = |m: &Memory| {
            (
                m.text.clone(),
                m.known_by.clone(),
                m.writer.clone(),
                m.tags.clone(),
                matches!(m.kind, Kind::Fact),
                m.weight_permille,
            )
        };
        let mut newest = BTreeMap::new();
        for m in self.memories.values() {
            let slot = newest.entry(key(m)).or_insert_with(|| m.id.clone());
            if (m.created_ms, &m.id) > (self.memories[slot.as_str()].created_ms, &*slot) {
                *slot = m.id.clone();
            }
        }
        let repeats: Vec<(String, String)> = self
            .memories
            .values()
            .filter(|m| newest[&key(m)] != m.id)
            .map(|m| (m.id.clone(), newest[&key(m)].clone()))
            .collect();
        for (old, keep) in repeats {
            let old = self.memories.remove(&old).ok_or(Error::Unknown)?;
            self.embeddings.remove(&old.id);
            let k = self.memories.get_mut(&keep).ok_or(Error::Unknown)?;
            k.last_unbidden_ms = k.last_unbidden_ms.max(old.last_unbidden_ms);
            k.pinned |= old.pinned;
            k.stability_ms = k.stability_ms.max(old.stability_ms);
            k.last_used_ms = k.last_used_ms.max(old.last_used_ms);
            k.uses = k.uses.saturating_add(old.uses);
            sweep.folded += 1;
        }
        let faded: Vec<String> = self
            .memories
            .keys()
            .filter(|id| {
                self.chance_ppm(id, now_ms)
                    .is_some_and(|c| c < FADED_BELOW_PPM)
            })
            .cloned()
            .collect();
        for id in faded {
            self.memories.remove(&id);
            self.embeddings.remove(&id);
            sweep.dropped += 1;
        }
        Ok(sweep)
    }

    /// `reader` looks at `thing` and sees `now` (`None` = it is gone). A change from
    /// what the reader last saw is returned once; the row then holds the new state.
    pub fn look(
        &mut self,
        reader: &str,
        thing: &str,
        now: Option<&str>,
        now_ms: u64,
    ) -> Result<Option<Diff>, Error> {
        check_id(reader, "reader")?;
        check_id(thing, "thing")?;
        if now.is_some_and(|state| state.len() > MAX_STATE_BYTES) {
            return Err(Error::Limit("last seen state"));
        }
        let total: usize = self.last_seen.values().map(BTreeMap::len).sum();
        let prior = self
            .last_seen
            .get(reader)
            .and_then(|rows| rows.get(thing))
            .map(|row| row.state.clone());
        if prior.is_none() && now.is_some() && total >= MAX_LAST_SEEN {
            return Err(Error::Limit("last seen"));
        }
        self.advance(now_ms)?;
        if prior.is_none() && now.is_none() {
            return Ok(None);
        }
        let rows = self.last_seen.entry(reader.into()).or_default();
        match (prior, now) {
            (None, Some(state)) => {
                rows.insert(
                    thing.into(),
                    LastSeen {
                        state: state.into(),
                        seen_ms: now_ms,
                    },
                );
                Ok(None)
            }
            (None, None) => Ok(None),
            (Some(was), Some(state)) if was == state => {
                if let Some(row) = rows.get_mut(thing) {
                    row.seen_ms = now_ms;
                }
                Ok(None)
            }
            (Some(was), Some(state)) => {
                rows.insert(
                    thing.into(),
                    LastSeen {
                        state: state.into(),
                        seen_ms: now_ms,
                    },
                );
                Ok(Some(Diff {
                    thing: thing.into(),
                    was,
                    now: Some(state.into()),
                }))
            }
            (Some(was), None) => {
                rows.remove(thing);
                if rows.is_empty() {
                    self.last_seen.remove(reader);
                }
                Ok(Some(Diff {
                    thing: thing.into(),
                    was,
                    now: None,
                }))
            }
        }
    }
}
