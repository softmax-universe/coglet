//! ADR-0048 component only: deterministic term lookup, not authorization or export.
//!
//! Snapshots persist versioned records, not caller-supplied postings. Decode validates
//! canonical bytes and rebuilds postings. All fallible mutations build a replacement
//! before swapping; imported identities and existing provenance cannot be changed.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};

pub const INDEX_VERSION: u32 = 1;
pub const MAX_RECORDS: usize = 2048;
pub const MAX_ID_BYTES: usize = 128;
pub const MAX_PROVENANCE_FIELD_BYTES: usize = 128;
pub const MAX_TEXT_BYTES: usize = 2048;
pub const MAX_TOTAL_TEXT_BYTES: usize = 256 * 1024;
pub const MAX_QUERY_BYTES: usize = 4096;
pub const MAX_TERM_BYTES: usize = 64;
pub const MAX_RECORD_TERMS: usize = 128;
pub const MAX_QUERY_TERMS: usize = 16;
pub const MAX_TERMS: usize = 4096;
pub const MAX_POSTINGS: usize = 16 * 1024;
/// Canonical snapshot byte ceiling, including metadata and JSON escaping.
pub const MAX_INDEX_BYTES: usize = 1024 * 1024;
pub const MAX_RESULTS: usize = 8;
/// One unit per scanned text byte and distinct record-term posting inserted.
pub const MAX_BUILD_WORK: usize = MAX_TOTAL_TEXT_BYTES + MAX_POSTINGS;
/// One unit per query byte and per posting-intersection comparison.
pub const MAX_QUERY_WORK: usize = MAX_QUERY_BYTES + 2 * MAX_POSTINGS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Imported,
    Local,
}

/// Opaque immutable classification supplied by a trusted embedding layer.
/// These labels are not evidence of authority or authenticated source custody.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub origin: Origin,
    pub source_id: String,
    pub source_generation: u64,
    pub owner_principal: String,
    pub scope: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexedRecord {
    pub id: String,
    pub text: String,
    pub revision: u64,
    pub provenance: Provenance,
}

/// Candidates only: deliberately no text, count of hidden matches, or relevance score.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub id: String,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexError {
    UnsupportedVersion,
    Malformed,
    Duplicate,
    Limit(&'static str),
    Immutable,
    RevisionConflict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Index {
    records: BTreeMap<String, IndexedRecord>,
    // Sorted integer positions refer to opaque-ID-ordered records.
    postings: BTreeMap<String, Vec<usize>>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u32,
    records: Vec<IndexedRecord>,
}

struct Work {
    used: usize,
    max: usize,
}
impl Work {
    fn add(&mut self, amount: usize) -> Result<(), IndexError> {
        self.used = self
            .used
            .checked_add(amount)
            .ok_or(IndexError::Limit("work"))?;
        if self.used > self.max {
            return Err(IndexError::Limit("work"));
        }
        Ok(())
    }
}

fn terms(text: &str, max_terms: usize, work: &mut Work) -> Result<BTreeSet<String>, IndexError> {
    work.add(text.len())?;
    let mut result = BTreeSet::new();
    // Non-ASCII UTF-8 bytes are separators; one-byte terms are retained.
    for term in text
        .as_bytes()
        .split(|b| !b.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
    {
        if term.len() > MAX_TERM_BYTES {
            return Err(IndexError::Limit("term bytes"));
        }
        result.insert(
            term.iter()
                .map(|b| char::from(b.to_ascii_lowercase()))
                .collect(),
        );
        if result.len() > max_terms {
            return Err(IndexError::Limit("term count"));
        }
    }
    Ok(result)
}

fn validate(record: &IndexedRecord) -> Result<(), IndexError> {
    let p = &record.provenance;
    if record.id.is_empty()
        || record.text.is_empty()
        || record.revision == 0
        || p.source_generation == 0
        || [&p.source_id, &p.owner_principal, &p.scope]
            .iter()
            .any(|s| s.is_empty())
    {
        return Err(IndexError::Malformed);
    }
    if record.id.len() > MAX_ID_BYTES {
        return Err(IndexError::Limit("id bytes"));
    }
    if record.text.len() > MAX_TEXT_BYTES {
        return Err(IndexError::Limit("text bytes"));
    }
    if [&p.source_id, &p.owner_principal, &p.scope]
        .iter()
        .any(|s| s.len() > MAX_PROVENANCE_FIELD_BYTES)
    {
        return Err(IndexError::Limit("provenance bytes"));
    }
    Ok(())
}

/// A writer that cannot grow beyond the snapshot ceiling, even under JSON escaping.
struct BoundedBytes(Vec<u8>);
impl Write for BoundedBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_INDEX_BYTES - self.0.len() {
            return Err(io::Error::other("snapshot limit"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Index {
    /// Validate the whole corpus and construct a bounded inverted index.
    /// This is trusted import/restore, not a local update or an authorization API.
    pub fn build(version: u32, records: Vec<IndexedRecord>) -> Result<Self, IndexError> {
        if version != INDEX_VERSION {
            return Err(IndexError::UnsupportedVersion);
        }
        if records.len() > MAX_RECORDS {
            return Err(IndexError::Limit("records"));
        }
        let mut ordered = BTreeMap::new();
        let mut text_bytes = 0;
        for record in records {
            validate(&record)?;
            text_bytes += record.text.len();
            if text_bytes > MAX_TOTAL_TEXT_BYTES {
                return Err(IndexError::Limit("total text"));
            }
            if ordered.insert(record.id.clone(), record).is_some() {
                return Err(IndexError::Duplicate);
            }
        }
        let mut postings: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        let mut posting_count = 0;
        let mut work = Work {
            used: 0,
            max: MAX_BUILD_WORK,
        };
        for (position, record) in ordered.values().enumerate() {
            for term in terms(&record.text, MAX_RECORD_TERMS, &mut work)? {
                posting_count += 1;
                if posting_count > MAX_POSTINGS {
                    return Err(IndexError::Limit("postings"));
                }
                work.add(1)?;
                postings.entry(term).or_default().push(position);
                if postings.len() > MAX_TERMS {
                    return Err(IndexError::Limit("terms"));
                }
            }
        }
        let index = Self {
            records: ordered,
            postings,
        };
        index.encode()?;
        Ok(index)
    }

    /// Stable compact JSON, with records ordered by opaque UTF-8 ID bytes.
    pub fn encode(&self) -> Result<Vec<u8>, IndexError> {
        #[derive(Serialize)]
        struct BorrowedSnapshot<'a> {
            version: u32,
            records: Vec<&'a IndexedRecord>,
        }
        let snapshot = BorrowedSnapshot {
            version: INDEX_VERSION,
            records: self.records.values().collect(),
        };
        let mut out = BoundedBytes(Vec::new());
        serde_json::to_writer(&mut out, &snapshot).map_err(|_| IndexError::Limit("index bytes"))?;
        Ok(out.0)
    }

    /// Refuse malformed, noncanonical, unsupported or oversized snapshots in full.
    pub fn decode(bytes: &[u8]) -> Result<Self, IndexError> {
        if bytes.len() > MAX_INDEX_BYTES {
            return Err(IndexError::Limit("index bytes"));
        }
        let snapshot: Snapshot =
            serde_json::from_slice(bytes).map_err(|_| IndexError::Malformed)?;
        let index = Self::build(snapshot.version, snapshot.records)?;
        if index.encode()? != bytes {
            return Err(IndexError::Malformed);
        }
        Ok(index)
    }

    /// AND of unique lowercase ASCII-alphanumeric terms. Invalid queries refuse,
    /// never truncate. Candidates are ascending opaque ID, limited only after AND.
    pub fn query(&self, text: &str, limit: usize) -> Result<Vec<Candidate>, IndexError> {
        if text.len() > MAX_QUERY_BYTES {
            return Err(IndexError::Limit("query bytes"));
        }
        if limit > MAX_RESULTS {
            return Err(IndexError::Limit("results"));
        }
        let mut work = Work {
            used: 0,
            max: MAX_QUERY_WORK,
        };
        let wanted = terms(text, MAX_QUERY_TERMS, &mut work)?;
        if wanted.is_empty() {
            return Err(IndexError::Malformed);
        }
        let mut matching: Option<Vec<usize>> = None;
        for term in wanted {
            let Some(posting) = self.postings.get(&term) else {
                return Ok(Vec::new());
            };
            matching = Some(match matching {
                None => {
                    work.add(posting.len())?;
                    posting.clone()
                }
                Some(previous) => {
                    let mut intersection = Vec::new();
                    let (mut left, mut right) = (0, 0);
                    while left < previous.len() && right < posting.len() {
                        work.add(1)?;
                        match previous[left].cmp(&posting[right]) {
                            std::cmp::Ordering::Less => left += 1,
                            std::cmp::Ordering::Greater => right += 1,
                            std::cmp::Ordering::Equal => {
                                intersection.push(previous[left]);
                                left += 1;
                                right += 1;
                            }
                        }
                    }
                    intersection
                }
            });
        }
        let positions = matching.unwrap_or_default();
        // One bounded linear walk avoids repeated position-based map lookups.
        let mut positions = positions.into_iter().take(limit).peekable();
        Ok(self
            .records
            .values()
            .enumerate()
            .filter_map(|(n, record)| {
                if positions.peek() == Some(&n) {
                    positions.next();
                    Some(Candidate {
                        id: record.id.clone(),
                        revision: record.revision,
                    })
                } else {
                    None
                }
            })
            .collect())
    }

    /// Atomic local create/update with exact expected revision. Creation requires
    /// revision 1 and no expectation; update requires exactly previous + 1.
    /// Provenance cannot change, including generation; imported IDs never update.
    pub fn write_local(
        &mut self,
        record: IndexedRecord,
        expected_revision: Option<u64>,
    ) -> Result<(), IndexError> {
        validate(&record)?;
        if record.provenance.origin != Origin::Local {
            return Err(IndexError::Immutable);
        }
        match self.records.get(&record.id) {
            Some(old) => {
                if old.provenance.origin == Origin::Imported || old.provenance != record.provenance
                {
                    return Err(IndexError::Immutable);
                }
                if expected_revision != Some(old.revision)
                    || old.revision.checked_add(1) != Some(record.revision)
                {
                    return Err(IndexError::RevisionConflict);
                }
            }
            None => {
                if expected_revision.is_some() || record.revision != 1 {
                    return Err(IndexError::RevisionConflict);
                }
                if self.records.len() == MAX_RECORDS {
                    return Err(IndexError::Limit("records"));
                }
            }
        }
        let mut records = self.records.clone();
        records.insert(record.id.clone(), record);
        let replacement = Self::build(INDEX_VERSION, records.into_values().collect())?;
        *self = replacement;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn work_counter_refuses_overflow_and_one_past_ceiling() {
        let mut work = Work {
            used: 0,
            max: MAX_BUILD_WORK,
        };
        assert_eq!(work.add(MAX_BUILD_WORK), Ok(()));
        assert_eq!(work.add(1), Err(IndexError::Limit("work")));
        let mut work = Work {
            used: usize::MAX,
            max: usize::MAX,
        };
        assert_eq!(work.add(1), Err(IndexError::Limit("work")));
    }
}
