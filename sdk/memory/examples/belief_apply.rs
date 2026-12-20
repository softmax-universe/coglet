//! Offline application of caller-recorded transactions. See belief_apply.md.
use coglet_memory::belief::{self, Abstain, Batch, Ledger, Observation, Resolution};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};

pub const MAX_INPUT_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_BATCHES: usize = 64;
pub const MAX_QUERIES: usize = 64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    // A string retains the caller's exact snapshot bytes until Ledger::reload.
    snapshot: String,
    batches: Vec<Batch>,
    queries: Vec<Query>,
    density_at: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Query {
    entity: Option<String>,
    predicate: String,
    at: u64,
}

#[derive(Serialize)]
struct Report<'a> {
    version: u32,
    cash_out_basis: &'static str,
    successor_snapshot: String,
    resolutions: Vec<QueryResult<'a>>,
    density: DensityResult,
}

#[derive(Serialize)]
struct QueryResult<'a> {
    query: &'a Query,
    resolution: Outcome<'a>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Outcome<'a> {
    Belief { observations: Vec<&'a Observation> },
    Abstain { reason: Reason },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Reason {
    IdentityRequired,
    NoEvidence,
    Conflict { observation_ids: Vec<String> },
}

#[derive(Serialize)]
struct DensityResult {
    at: u64,
    conflicting: usize,
    active: usize,
}

/// No report or successor accompanies an error. Index is zero-based, and only
/// present for an append failure. Claim strings are retained as data, not logs.
#[derive(Debug, Serialize)]
pub struct Failure {
    stage: &'static str,
    batch_index: Option<usize>,
    error: FailureKind,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum FailureKind {
    Usage,
    Read,
    InputLimit,
    MalformedInput,
    RequestLimit,
    InvalidQuery,
    Limit,
    Invalid { detail: &'static str },
    Duplicate,
    MissingEndpoint,
    Cycle,
    CashOutRequired { claim: String },
    CashOutFailed { claim: String },
    Snapshot,
    Encode,
}

fn failure(stage: &'static str, error: FailureKind) -> Failure {
    Failure {
        stage,
        batch_index: None,
        error,
    }
}

fn ledger_failure(
    stage: &'static str,
    batch_index: Option<usize>,
    error: belief::Error,
) -> Failure {
    let error = match error {
        belief::Error::Limit => FailureKind::Limit,
        belief::Error::Invalid(detail) => FailureKind::Invalid { detail },
        belief::Error::Duplicate => FailureKind::Duplicate,
        belief::Error::MissingEndpoint => FailureKind::MissingEndpoint,
        belief::Error::Cycle => FailureKind::Cycle,
        belief::Error::CashOutRequired(claim) => FailureKind::CashOutRequired { claim },
        belief::Error::CashOutFailed(claim) => FailureKind::CashOutFailed { claim },
        belief::Error::Snapshot => FailureKind::Snapshot,
    };
    Failure {
        stage,
        batch_index,
        error,
    }
}

/// Pure, bounded transaction runner; input bytes are borrowed and never modified.
/// Serialization starts only after all mutations and queries have been validated.
pub fn apply(bytes: &[u8]) -> Result<Vec<u8>, Failure> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(failure("input", FailureKind::InputLimit));
    }
    let request: Request =
        serde_json::from_slice(bytes).map_err(|_| failure("input", FailureKind::MalformedInput))?;
    if request.batches.len() > MAX_BATCHES || request.queries.len() > MAX_QUERIES {
        return Err(failure("input", FailureKind::RequestLimit));
    }
    for query in &request.queries {
        let valid = |s: &str| !s.is_empty() && s.len() <= belief::MAX_ID_BYTES;
        if !valid(&query.predicate) || query.entity.as_deref().is_some_and(|s| !valid(s)) {
            return Err(failure("input", FailureKind::InvalidQuery));
        }
    }
    let mut ledger = Ledger::reload(request.snapshot.as_bytes())
        .map_err(|e| ledger_failure("snapshot", None, e))?;
    for (index, batch) in request.batches.into_iter().enumerate() {
        ledger
            .append(batch)
            .map_err(|e| ledger_failure("append", Some(index), e))?;
    }
    let successor = ledger
        .snapshot()
        .map_err(|e| ledger_failure("snapshot", None, e))?;
    let successor_snapshot =
        String::from_utf8(successor).map_err(|_| failure("output", FailureKind::Encode))?;
    let resolutions = request
        .queries
        .iter()
        .map(|query| {
            let resolution =
                match ledger.resolve(query.entity.as_deref(), &query.predicate, query.at) {
                    Resolution::Belief(observations) => Outcome::Belief { observations },
                    Resolution::Abstain(reason) => Outcome::Abstain {
                        reason: match reason {
                            Abstain::IdentityRequired => Reason::IdentityRequired,
                            Abstain::NoEvidence => Reason::NoEvidence,
                            Abstain::Conflict(observation_ids) => {
                                Reason::Conflict { observation_ids }
                            }
                        },
                    },
                };
            QueryResult { query, resolution }
        })
        .collect();
    let density = ledger.contradiction_density(request.density_at);
    let report = Report {
        version: 1,
        cash_out_basis: "caller_recorded_not_sensor_verification",
        successor_snapshot,
        resolutions,
        density: DensityResult {
            at: request.density_at,
            conflicting: density.conflicting,
            active: density.active,
        },
    };
    let mut output =
        serde_json::to_vec(&report).map_err(|_| failure("output", FailureKind::Encode))?;
    output.push(b'\n');
    Ok(output)
}

/// Read at most limit+1 bytes, including when the path is a pipe or grows while
/// being read. No metadata-based size check and no writes to caller-owned files.
pub fn read_and_apply(reader: impl Read) -> Result<Vec<u8>, Failure> {
    let mut bytes = Vec::new();
    reader
        .take((MAX_INPUT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| failure("input", FailureKind::Read))?;
    apply(&bytes)
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let result = match (args.next(), args.next()) {
        (Some(path), None) => std::fs::File::open(path)
            .map_err(|_| failure("input", FailureKind::Read))
            .and_then(read_and_apply),
        _ => Err(failure("input", FailureKind::Usage)),
    };
    match result {
        Ok(output) => {
            // A broken output pipe can truncate transport; it never emits a
            // partial-success JSON object for a rejected input transaction.
            if io::stdout().lock().write_all(&output).is_err() {
                std::process::exit(1);
            }
        }
        Err(error) => {
            let _ = serde_json::to_writer(io::stderr().lock(), &error);
            let _ = writeln!(io::stderr());
            std::process::exit(1);
        }
    }
}
