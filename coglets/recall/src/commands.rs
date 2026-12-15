//! Private command data, not a frozen wire extension or authorization protocol.
use coglet_guest_rust::{Event, HostError};
use coglet_memory::recall::{Config, Hit, Kind, NewMemory, Op, Outcome, Query};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub writer: String,
    pub witnesses: Vec<String>,
    pub reader: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Install {
    pub version: u32,
    pub forgetfulness_permille: u32,
    pub baseline_ppm: u32,
    pub cooldown_ms: u64,
    pub bindings: BTreeMap<String, Binding>,
    /// Trusted-local installer opt-in; omitted/false preserves the original command set.
    #[serde(default, skip_serializing_if = "is_false")]
    pub last_seen: bool,
}
fn is_false(value: &bool) -> bool {
    !value
}
impl Install {
    pub fn config(&self) -> Result<Config, HostError> {
        let id = |s: &str| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control);
        if self.version != 1
            || self.bindings.is_empty()
            || self.bindings.len() > 8
            || self.bindings.iter().any(|(source, b)| {
                !source.starts_with("coglet:")
                    || source.len() != 71
                    || !source[7..].bytes().all(|c| c.is_ascii_hexdigit())
                    || !id(&b.writer)
                    || !id(&b.reader)
                    || b.witnesses.len() >= 64
                    || b.witnesses.iter().any(|w| !id(w))
            })
        {
            return Err(HostError::InvalidArgument);
        }
        Ok(Config {
            forgetfulness_permille: self.forgetfulness_permille,
            baseline_ppm: self.baseline_ppm,
            cooldown_ms: self.cooldown_ms,
        })
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u32,
    command: Command,
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Remember {
        id: String,
        text: String,
        tags: Vec<String>,
        kind: Kind,
        weight_permille: u32,
        pinned: bool,
    },
    Embed {
        key: String,
        vector: Vec<i16>,
    },
    Recall {
        text: String,
        tags: Vec<String>,
        embedding: Option<String>,
        seed: u64,
        limit: usize,
    },
    Unbidden {
        text: String,
        tags: Vec<String>,
        embedding: Option<String>,
        seed: u64,
    },
    ForgetFaded {},
    Look {
        thing: String,
        // Require explicit null for disappearance; a missing field is not an observation.
        #[serde(deserialize_with = "Deserialize::deserialize")]
        now: Option<String>,
    },
}
pub fn operation(event: &Event, install: &Install) -> Result<Op, HostError> {
    let binding = install
        .bindings
        .get(&event.source)
        .ok_or(HostError::PermissionDenied)?;
    if event.kind != "recall.command" {
        return Err(HostError::InvalidArgument);
    }
    let payload = serde_json::to_value(&event.payload).map_err(|_| HostError::InvalidArgument)?;
    let env: Envelope = serde_json::from_value(payload).map_err(|_| HostError::InvalidArgument)?;
    if env.version != 1 {
        return Err(HostError::InvalidArgument);
    }
    let now_ms = event.logical_time;
    let query = |text, tags, embedding, seed, limit| Query {
        reader: binding.reader.clone(),
        text,
        tags,
        embedding,
        seed,
        limit,
    };
    Ok(match env.command {
        Command::Remember {
            id,
            text,
            tags,
            kind,
            weight_permille,
            pinned,
        } => Op::Remember(NewMemory {
            id,
            text,
            tags,
            kind,
            weight_permille,
            pinned,
            now_ms,
            writer: binding.writer.clone(),
            witnesses: binding.witnesses.clone(),
        }),
        Command::Embed { key, vector } => Op::Embed { key, vector },
        Command::Recall {
            text,
            tags,
            embedding,
            seed,
            limit,
        } => {
            if limit == 0 || limit > 8 {
                return Err(HostError::InvalidArgument);
            }
            Op::Recall {
                query: query(text, tags, embedding, seed, limit),
                now_ms,
            }
        }
        Command::Unbidden {
            text,
            tags,
            embedding,
            seed,
        } => Op::Unbidden {
            query: query(text, tags, embedding, seed, 1),
            now_ms,
        },
        Command::ForgetFaded {} => Op::ForgetFaded { now_ms },
        Command::Look { thing, now } => {
            if !install.last_seen {
                return Err(HostError::PermissionDenied);
            }
            Op::Look {
                reader: binding.reader.clone(),
                thing,
                now,
                now_ms,
            }
        }
    })
}
/// Guest-owned serialization of the SDK last-seen result (no SDK wire change).
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LastSeenDiff {
    pub thing: String,
    pub was: String,
    pub now: Option<String>,
}
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reply {
    Done,
    Hits { hits: Vec<Hit> },
    Swept { folded: usize, dropped: usize },
    Diff { diff: Option<LastSeenDiff> },
}
impl TryFrom<Outcome> for Reply {
    type Error = HostError;
    fn try_from(o: Outcome) -> Result<Self, Self::Error> {
        Ok(match o {
            Outcome::Done => Self::Done,
            Outcome::Hits(hits) => Self::Hits { hits },
            Outcome::Swept(s) => Self::Swept {
                folded: s.folded,
                dropped: s.dropped,
            },
            Outcome::Diff(diff) => Self::Diff {
                diff: diff.map(|d| LastSeenDiff {
                    thing: d.thing,
                    was: d.was,
                    now: d.now,
                }),
            },
        })
    }
}
