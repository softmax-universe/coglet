//! Opt-in data-only wrapper. Candidates come exclusively from the admitted index;
//! caller episode/score/ID fields never grant authority. Runtime rollback owns writes.
use coglet_guest_rust::HostError;
pub use coglet_memory::influence::MAX_LEDGER_BYTES;
use coglet_memory::{
    index::Index,
    influence::{Feedback, Ledger},
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Candidate {
    id: String,
    revision: u64,
    weight_ppm: i64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    inbox_id: String,
    episode: u64,
    candidates: Vec<Candidate>,
}
fn invalid<T>(_: T) -> HostError {
    HostError::InvalidArgument
}
pub(crate) fn restore(bytes: Option<&str>) -> Result<Option<Ledger>, HostError> {
    bytes
        .map(|b| Ledger::decode(b.as_bytes()).map_err(invalid))
        .transpose()
}
pub(crate) fn snapshot(ledger: Option<&Ledger>) -> Result<Option<String>, HostError> {
    ledger
        .map(|l| String::from_utf8(l.encode().map_err(invalid)?).map_err(invalid))
        .transpose()
}
pub(crate) fn query(
    ledger: &mut Option<Ledger>,
    index: &Index,
    inbox_id: &str,
    text: &str,
    limit: usize,
    episode: u64,
) -> Result<Entry, HostError> {
    // Do not accept a caller candidate list or widen the index query limit.
    let candidates = index.query(text, limit).map_err(invalid)?;
    let l = ledger.get_or_insert_with(Ledger::new);
    // Even an empty query must not disguise an episode replay.
    if episode == 0 || episode <= l.last_episode() {
        return Err(HostError::InvalidArgument);
    }
    let ranked = if candidates.is_empty() {
        Vec::new()
    } else {
        l.serve(episode, &candidates).map_err(invalid)?
    };
    Ok(Entry {
        inbox_id: inbox_id.into(),
        episode,
        candidates: ranked
            .into_iter()
            .map(|c| Candidate {
                id: c.id,
                revision: c.revision,
                weight_ppm: c.weight_ppm,
            })
            .collect(),
    })
}
pub(crate) fn feedback(
    ledger: &mut Option<Ledger>,
    index: &Index,
    episode: u64,
    id: &str,
    revision: u64,
    score_permille: i32,
) -> Result<(), HostError> {
    // A local write may have revised the index since serve, without another query.
    // Check the current exact revision as well as the ledger's served binding.
    let value: serde_json::Value =
        serde_json::from_slice(&index.encode().map_err(invalid)?).map_err(invalid)?;
    if !value["records"]
        .as_array()
        .ok_or(HostError::InvalidArgument)?
        .iter()
        .any(|r| r["id"] == id && r["revision"].as_u64() == Some(revision))
    {
        return Err(HostError::InvalidArgument);
    }
    match ledger
        .as_mut()
        .ok_or(HostError::InvalidArgument)?
        .record_outcome(episode, id, revision, score_permille)
        .map_err(invalid)?
    {
        Feedback::Applied => Ok(()),
        Feedback::Duplicate => Err(HostError::Conflict),
    }
}
pub(crate) fn valid_entries(entries: &[Entry]) -> bool {
    entries.len() <= super::MAX_BATCH
        && entries.iter().all(|e| {
            e.inbox_id.len() == 32
                && e.inbox_id.bytes().all(|b| b.is_ascii_hexdigit())
                && e.episode != 0
                && e.candidates.len() <= 8
                && e.candidates.iter().all(|c| {
                    !c.id.is_empty()
                        && c.id.len() <= 128
                        && !c.id.chars().any(char::is_control)
                        && c.revision != 0
                        && (-1_000_000..=1_000_000).contains(&c.weight_ppm)
                })
                && e.candidates.windows(2).all(|c| {
                    c[0].weight_ppm > c[1].weight_ppm
                        || (c[0].weight_ppm == c[1].weight_ppm && c[0].id < c[1].id)
                })
                && {
                    let ids: std::collections::BTreeSet<_> =
                        e.candidates.iter().map(|c| &c.id).collect();
                    ids.len() == e.candidates.len()
                }
        })
}
