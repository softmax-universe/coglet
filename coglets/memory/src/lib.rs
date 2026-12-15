//! Trusted-local runner component; provenance labels are NOT authorization.
//! Ordinary runtime transaction custody is required for every file write.
use beliefs::{BeliefCommand, Claim, Entry, Ledger, Query};
use coglet_guest_rust::{Context, Event, Host, HostError};
use coglet_memory::index::{Index, IndexedRecord, MAX_INDEX_BYTES, Origin};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const SEED: &str = "/code/memory/seed.json";
pub const STATE: &str = "/data/memory-state.json";
pub const CANDIDATES: &str = "/data/memory-candidates.json";
pub const MAX_INBOX_BYTES: usize = 1024 * 1024;
pub const MAX_COMMAND_BYTES: usize = 16 * 1024;
pub const MAX_BATCH: usize = 16;
pub const MAX_CANDIDATE_BYTES: usize = 64 * 1024;
pub const MAX_STATE_BYTES: usize = 2 * MAX_INDEX_BYTES
    + 2 * MAX_CANDIDATE_BYTES
    + beliefs::MAX_LEDGER_BYTES
    + 2 * influence::MAX_LEDGER_BYTES
    + 1024;
pub const CONTRACT_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    version: u32,
    next_index: u64,
    index: String,
    candidates: String,
    /// Append-only belief claims; absent (and byte-identical to older
    /// snapshots) until the first belief command is committed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    beliefs: Vec<Claim>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    influence: Option<String>,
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
    InfluenceQuery {
        text: String,
        limit: usize,
        episode: u64,
    },
    InfluenceFeedback {
        episode: u64,
        id: String,
        revision: u64,
        score_permille: i32,
    },
    Query {
        text: String,
        limit: usize,
    },
    BeliefAppend {
        claim: Claim,
    },
    BeliefResolve {
        query: Query,
    },
    BeliefDensity {
        namespace: String,
    },
    Write {
        record: IndexedRecord,
        expected_revision: Option<u64>,
    },
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Candidate {
    id: String,
    revision: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    inbox_id: String,
    candidates: Vec<Candidate>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Output {
    version: u32,
    next_index: u64,
    replies: Vec<Reply>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    beliefs: Vec<Entry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    influence: Vec<influence::Entry>,
}
fn invalid<T>(_: T) -> HostError {
    HostError::InvalidArgument
}
fn object(bytes: &[u8], max: usize) -> Result<Value, HostError> {
    if bytes.len() > max {
        return Err(HostError::ResourceExhausted);
    }
    let value: Value = serde_json::from_slice(bytes).map_err(invalid)?;
    if !value.is_object() {
        return Err(HostError::InvalidArgument);
    }
    Ok(value)
}
fn command(payload: &Value) -> Result<Command, HostError> {
    if !payload.is_object() || !payload["command"].is_object() {
        return Err(HostError::InvalidArgument);
    }
    if payload["command"]["op"] == "write"
        && (!payload["command"]["record"].is_object()
            || !payload["command"]["record"]["provenance"].is_object())
    {
        return Err(HostError::InvalidArgument);
    }
    let envelope: Envelope =
        serde_json::from_slice(&serde_json::to_vec(payload).map_err(invalid)?).map_err(invalid)?;
    if envelope.version != CONTRACT_VERSION {
        return Err(HostError::InvalidArgument);
    }
    Ok(envelope.command)
}

/// Guest wire-compatible namespaced belief API, implemented by the memory SDK.
pub use coglet_memory::belief::namespaced as beliefs;
pub mod coworld;
mod inbox;
mod influence;
#[cfg(not(target_arch = "wasm32"))]
pub mod sleep;

fn belief_entry(
    row: &Value,
    ledger: &mut Ledger,
    command: BeliefCommand,
) -> Result<Entry, HostError> {
    Ok(Entry {
        inbox_id: row["id"].as_str().ok_or(HostError::InvalidArgument)?.into(),
        reply: beliefs::apply(ledger, command),
    })
}
#[cfg_attr(not(feature = "coworld"), coglet_guest_rust::coglet)]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    if events.is_empty() || events.len() > MAX_BATCH {
        return Err(HostError::ResourceExhausted);
    }
    let mut ledger = Ledger::new();
    let mut influence = None;
    let (mut state, mut index) = match (ctx.read_file(STATE)?, ctx.read_file(CANDIDATES)?) {
        (Some(bytes), Some(candidates)) => {
            object(&bytes, MAX_STATE_BYTES)?;
            let state: State = serde_json::from_slice(&bytes).map_err(invalid)?;
            if state.version != CONTRACT_VERSION
                || serde_json::to_vec(&state).map_err(invalid)? != bytes
            {
                return Err(HostError::InvalidArgument);
            }
            let index = Index::decode(state.index.as_bytes()).map_err(invalid)?;
            ledger = Ledger::from_claims(state.beliefs.clone()).map_err(invalid)?;
            influence = influence::restore(state.influence.as_deref())?;
            object(&candidates, MAX_CANDIDATE_BYTES)?;
            let output: Output = serde_json::from_slice(&candidates).map_err(invalid)?;
            if output.version != CONTRACT_VERSION
                || output.next_index != state.next_index
                || state.candidates.as_bytes() != candidates
                || serde_json::to_vec(&output).map_err(invalid)? != candidates
                || output.replies.len() > MAX_BATCH
                || output.beliefs.len() > MAX_BATCH
                || !influence::valid_entries(&output.influence)
                || output.beliefs.iter().any(|e| {
                    e.inbox_id.len() != 32 || !e.inbox_id.bytes().all(|b| b.is_ascii_hexdigit())
                })
                || output.replies.iter().any(|reply| {
                    reply.inbox_id.len() != 32
                        || !reply.inbox_id.bytes().all(|b| b.is_ascii_hexdigit())
                        || reply.candidates.len() > 8
                        || reply
                            .candidates
                            .iter()
                            .any(|c| c.id.is_empty() || c.id.len() > 128 || c.revision == 0)
                        || reply.candidates.windows(2).any(|c| c[0].id >= c[1].id)
                })
            {
                return Err(HostError::InvalidArgument);
            }
            (state, index)
        }
        (None, None) => {
            let bytes = ctx.read_file(SEED)?.ok_or(HostError::InvalidArgument)?;
            let value = object(&bytes, MAX_INDEX_BYTES)?;
            let records = value["records"]
                .as_array()
                .ok_or(HostError::InvalidArgument)?;
            if records.iter().any(|r| {
                !r.is_object()
                    || !r["provenance"].is_object()
                    || r["provenance"]["origin"] != "imported"
            }) {
                return Err(HostError::InvalidArgument);
            }
            let index = Index::decode(&bytes).map_err(invalid)?;
            (
                State {
                    version: CONTRACT_VERSION,
                    next_index: 0,
                    index: String::new(),
                    candidates: String::new(),
                    beliefs: Vec::new(),
                    influence: None,
                },
                index,
            )
        }
        _ => return Err(HostError::InvalidArgument),
    };
    let mut changed = state.index.is_empty();
    let mut replies = Vec::new();
    let mut belief_replies = Vec::new();
    let mut influence_replies = Vec::new();
    // The inbox cannot rotate. Validate restore cursor even on manage/duplicate wakes.
    let (line_count, lines) = inbox::announced_rows(ctx, events)?;
    if state.next_index > line_count {
        return Err(HostError::InvalidArgument);
    }
    for event in events {
        if event.kind == "runtime.manage_step" {
            continue;
        }
        if event.kind != "runtime.inbox" {
            return Err(HostError::InvalidArgument);
        }
        let position = event
            .payload
            .get("index")
            .and_then(coglet_types::Value::as_integer)
            .and_then(|i| u64::try_from(i).ok())
            .ok_or(HostError::InvalidArgument)?;
        let line = lines.get(&position).ok_or(HostError::InvalidArgument)?;
        let row = object(line, MAX_COMMAND_BYTES)?;
        if serde_json::to_vec(&row).map_err(invalid)? != **line {
            return Err(HostError::InvalidArgument);
        }
        let wire = coglet_types::Value::serialized(&row).map_err(invalid)?;
        coglet_types::validate("abi::inbox-message", &wire).map_err(invalid)?;
        let enclosed: Event = serde_json::from_value(row["event"].clone()).map_err(invalid)?;
        if row["index"].as_u64() != Some(position)
            || row["id"].as_str()
                != event
                    .payload
                    .get("id")
                    .and_then(coglet_types::Value::as_text)
            || row["sender"].as_str() != Some(enclosed.source.as_str())
            || enclosed.correlation_id != event.correlation_id
            || enclosed.kind != "memory.command"
        {
            return Err(HostError::InvalidArgument);
        }
        // Older wakes cannot remap or rerun a committed command. The immutable
        // host inbox is the retained intent; this cursor is journaled with index.
        if position < state.next_index {
            continue;
        }
        if position != state.next_index {
            return Err(HostError::Conflict);
        }
        match command(&row["event"]["payload"])? {
            Command::InfluenceQuery {
                text,
                limit,
                episode,
            } => {
                influence_replies.push(influence::query(
                    &mut influence,
                    &index,
                    row["id"].as_str().ok_or(HostError::InvalidArgument)?,
                    &text,
                    limit,
                    episode,
                )?);
            }
            Command::InfluenceFeedback {
                episode,
                id,
                revision,
                score_permille,
            } => {
                influence::feedback(
                    &mut influence,
                    &index,
                    episode,
                    &id,
                    revision,
                    score_permille,
                )?;
            }
            Command::Query { text, limit } => {
                let candidates = index
                    .query(&text, limit)
                    .map_err(invalid)?
                    .into_iter()
                    .map(|c| Candidate {
                        id: c.id,
                        revision: c.revision,
                    })
                    .collect();
                replies.push(Reply {
                    inbox_id: row["id"].as_str().ok_or(HostError::InvalidArgument)?.into(),
                    candidates,
                });
            }
            Command::BeliefAppend { claim } => belief_replies.push(belief_entry(
                &row,
                &mut ledger,
                BeliefCommand::Append(Box::new(claim)),
            )?),
            Command::BeliefResolve { query } => belief_replies.push(belief_entry(
                &row,
                &mut ledger,
                BeliefCommand::Resolve(query),
            )?),
            Command::BeliefDensity { namespace } => belief_replies.push(belief_entry(
                &row,
                &mut ledger,
                BeliefCommand::Density(namespace),
            )?),
            Command::Write {
                record,
                expected_revision,
            } => {
                if record.provenance.origin != Origin::Local {
                    return Err(HostError::InvalidArgument);
                }
                index
                    .write_local(record, expected_revision)
                    .map_err(invalid)?;
            }
        }
        state.next_index = state
            .next_index
            .checked_add(1)
            .ok_or(HostError::ResourceExhausted)?;
        changed = true;
    }
    if changed {
        state.index = String::from_utf8(index.encode().map_err(invalid)?).map_err(invalid)?;
        state.beliefs = ledger.claims().to_vec();
        state.influence = influence::snapshot(influence.as_ref())?;
        let output = serde_json::to_vec(&Output {
            version: CONTRACT_VERSION,
            next_index: state.next_index,
            replies,
            beliefs: belief_replies,
            influence: influence_replies,
        })
        .map_err(invalid)?;
        if output.len() > MAX_CANDIDATE_BYTES {
            return Err(HostError::ResourceExhausted);
        }
        // One-way exact-byte binding, not a self-referential hash or authority proof.
        state.candidates = String::from_utf8(output.clone()).map_err(invalid)?;
        let state_bytes = serde_json::to_vec(&state).map_err(invalid)?;
        if state_bytes.len() > MAX_STATE_BYTES {
            return Err(HostError::ResourceExhausted);
        }
        // Host MUST stage both writes and discard both if either fails.
        ctx.write_file(STATE, &state_bytes)?;
        ctx.write_file(CANDIDATES, &output)?;
    }
    Ok(())
}
