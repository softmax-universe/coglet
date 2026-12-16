//! Pure ADVISORY presentation projection over caller-authorized metadata.
//!
//! NOT an authorization boundary. The caller must authorize ALL supplied input,
//! including excluded records and unused groups, before calling this helper.
//! Returned IDs are not grants or handles for reading private memory. No storage,
//! network, models, clocks, global state, grant changes or prompt injection occur.
//!
//! The writer counts as a witness. A reader sees its witnessed records plus those
//! with a witness in a current Shared group containing the reader. PerCharacter
//! never broadens the view. This is one hop, not transitive knowledge transfer.
//! Reproject after departure: group-only knowledge disappears; own witnessed
//! records remain. The caller owns membership snapshots and any rendered caches.

use std::collections::BTreeSet;
use std::fmt;

// Inclusive local presentation bounds; these are not wire limits or permissions.
pub const MAX_RECORDS: usize = 2048;
pub const MAX_GROUPS: usize = 64;
pub const MAX_WITNESSES: usize = 64;
pub const MAX_MEMBERS: usize = 64;
pub const MAX_ID_BYTES: usize = 128;

/// Already-authorized metadata, not a private-memory lookup handle.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MemoryViewRecord {
    pub id: String,
    pub writer_id: String,
    /// The writer may appear once explicitly; it also counts when absent here.
    pub witness_ids: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sharing {
    Shared,
    PerCharacter,
}

/// Current membership supplied afresh by the caller, not retained by projection.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MemoryViewGroup {
    pub id: String,
    pub sharing: Sharing,
    pub member_ids: Vec<String>,
}

/// Atomic refusal: no partial result and no changes to caller data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Limit(&'static str),
    InvalidId,
    DuplicateId,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Limit(field) => write!(f, "memory view: {field} limit exceeded"),
            Self::InvalidId => f.write_str("memory view: invalid ID"),
            Self::DuplicateId => f.write_str("memory view: duplicate ID"),
        }
    }
}
impl std::error::Error for Error {}

/// Return detached record IDs in ascending raw UTF-8 order (no normalization or
/// case folding). All IDs must be nonempty, control-free and <=128 UTF-8 bytes.
/// Rust strings already guarantee valid UTF-8. Duplicates in each record-ID,
/// group-ID, witness or member collection refuse; cross-collection reuse is fine.
/// The effective witness set, INCLUDING the writer, must fit MAX_WITNESSES.
///
/// Validate the entire snapshot, even excluded records/unused PerCharacter groups,
/// before producing output. Work and temporary sets are bounded by the local
/// caps. Success and refusal leave all input unchanged. The caller can explicitly
/// join returned IDs to authorized payloads, then run recall and rendering.
pub fn project(
    records: &[MemoryViewRecord],
    reader_id: &str,
    groups: &[MemoryViewGroup],
) -> Result<Vec<String>, Error> {
    if records.len() > MAX_RECORDS {
        return Err(Error::Limit("records"));
    }
    if groups.len() > MAX_GROUPS {
        return Err(Error::Limit("groups"));
    }
    check_id(reader_id)?;
    let mut record_ids = BTreeSet::new();
    let mut witnesses = Vec::with_capacity(records.len());
    for record in records {
        check_unique(&mut record_ids, &record.id)?;
        check_id(&record.writer_id)?;
        let mut known = collection(&record.witness_ids, MAX_WITNESSES, "witnesses")?;
        known.insert(record.writer_id.as_str());
        if known.len() > MAX_WITNESSES {
            return Err(Error::Limit("witnesses"));
        }
        witnesses.push(known);
    }
    let mut group_ids = BTreeSet::new();
    let mut shared_peers = BTreeSet::new();
    for group in groups {
        check_unique(&mut group_ids, &group.id)?;
        let members = collection(&group.member_ids, MAX_MEMBERS, "members")?;
        if group.sharing == Sharing::Shared && members.contains(reader_id) {
            shared_peers.extend(members);
        }
    }
    let mut result: Vec<String> = records
        .iter()
        .zip(witnesses)
        .filter(|(_, known)| known.contains(reader_id) || !known.is_disjoint(&shared_peers))
        .map(|(record, _)| record.id.clone())
        .collect();
    result.sort();
    Ok(result)
}

fn check_id(id: &str) -> Result<(), Error> {
    if id.len() > MAX_ID_BYTES {
        return Err(Error::Limit("id bytes"));
    }
    if id.is_empty() || id.chars().any(char::is_control) {
        return Err(Error::InvalidId);
    }
    Ok(())
}

fn check_unique<'a>(set: &mut BTreeSet<&'a str>, id: &'a str) -> Result<(), Error> {
    check_id(id)?;
    if !set.insert(id) {
        return Err(Error::DuplicateId);
    }
    Ok(())
}

fn collection<'a>(
    ids: &'a [String],
    maximum: usize,
    field: &'static str,
) -> Result<BTreeSet<&'a str>, Error> {
    if ids.len() > maximum {
        return Err(Error::Limit(field));
    }
    let mut result = BTreeSet::new();
    for id in ids {
        check_unique(&mut result, id)?;
    }
    Ok(result)
}
