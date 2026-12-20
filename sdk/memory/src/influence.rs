//! Opt-in outcome-weighted retrieval influence over [`crate::index`] (MemCryst component).
//!
//! A [`Ledger`] never touches record text, provenance or revisions. It remembers which
//! exact `(record id, revision)` pairs were served in which caller-numbered episode and
//! folds bounded outcome scores into one fixed-point weight per record revision. The
//! weight only re-orders candidates the caller already obtained (and authorized) from
//! [`Index::query`]; it can neither add nor remove a candidate.
//!
//! Determinism: integers only, no clock, no randomness. Ranking is weight descending,
//! then opaque record ID ascending. Every mutation is atomic (build a replacement, check
//! bounds, swap). The canonical snapshot is compact JSON and decode refuses anything
//! that does not re-encode to the same bytes.
//!
//! Replay safety with bounded history: episode numbers must strictly increase, so once an
//! episode is evicted from the retained window its number can never be served again and
//! feedback for it refuses ([`InfluenceError::Evicted`]). Eviction therefore cannot be
//! used to double-count an outcome. Folded weights survive eviction.
//!
//! Revisions: weights belong to one exact revision. Serving a newer revision of a record
//! restarts its weight at zero; feedback bound to an older served revision then refuses
//! ([`InfluenceError::Stale`]). Serving an older revision than already tracked refuses.
//!
//! Records never scored and no longer referenced by a retained episode are pruned only
//! when the record bound would otherwise be exceeded; scored records are never dropped.
use crate::index::{Candidate, Index, IndexError, MAX_ID_BYTES, MAX_RESULTS};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const LEDGER_VERSION: u32 = 1;
/// Outcome scores are signed permille: `-1000` (harmful) ..= `1000` (helpful).
pub const MIN_SCORE_PERMILLE: i32 = -1000;
pub const MAX_SCORE_PERMILLE: i32 = 1000;
/// Fixed-point scale of [`Ledger::weight_ppm`]: `1_000_000` is a perfect record.
pub const PPM: i64 = 1_000_000;
/// Pseudo-observations of score 0 that damp weights of rarely scored records.
pub const PRIOR_OUTCOMES: i64 = 4;
/// Most distinct records tracked (matches the index record ceiling).
pub const MAX_TRACKED_RECORDS: usize = 2048;
/// Most episodes retained for feedback; older ones are evicted first-in first-out.
pub const MAX_EPISODES: usize = 256;
/// Most records one episode can serve.
pub const MAX_SERVED_PER_EPISODE: usize = MAX_RESULTS;
/// Most outcomes folded into one record revision.
pub const MAX_OUTCOMES_PER_RECORD: u32 = 1_000_000;
/// Canonical snapshot byte ceiling.
pub const MAX_LEDGER_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InfluenceError {
    /// Malformed ID, revision, candidate list or snapshot.
    Invalid(&'static str),
    /// A bound was reached; nothing changed.
    Limit(&'static str),
    /// Episode numbers must strictly increase (also forbids re-serving an evicted one).
    EpisodeOrder,
    /// Feedback names an episode that was never served.
    UnknownEpisode,
    /// Feedback names an episode already evicted from the retained window.
    Evicted,
    /// The record was not served in that episode.
    NotServed,
    /// Feedback revision differs from the revision served in that episode.
    RevisionMismatch,
    /// The record was revised after it was served; feedback for the old revision refuses.
    Stale,
    /// Score outside `-1000..=1000`.
    ScoreRange,
    /// A different score was already recorded for this episode and record.
    Conflict,
    Index(IndexError),
}

impl From<IndexError> for InfluenceError {
    fn from(error: IndexError) -> Self {
        Self::Index(error)
    }
}

/// Result of an accepted feedback call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feedback {
    Applied,
    /// Same episode, record, revision and score as before: no state change.
    Duplicate,
}

/// A candidate with its influence weight. Text and provenance stay in the index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ranked {
    pub id: String,
    pub revision: u64,
    pub weight_ppm: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tally {
    revision: u64,
    count: u32,
    sum_permille: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Episode {
    served: BTreeMap<String, u64>,
    outcomes: BTreeMap<String, i32>,
}

/// Restore only through [`Ledger::decode`], which validates the full snapshot.
/// ```compile_fail
/// let _: coglet_memory::influence::Ledger = serde_json::from_str("{}").unwrap();
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Ledger {
    version: u32,
    /// Highest episode number ever served; `0` before the first.
    last_episode: u64,
    /// Every episode `<= evicted_through` has left the window and can never return.
    evicted_through: u64,
    records: BTreeMap<String, Tally>,
    episodes: BTreeMap<u64, Episode>,
}

// Only decode can restore a Ledger: generic serde deserialization must not bypass
// invariant validation or the canonical byte ceiling.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u32,
    last_episode: u64,
    evicted_through: u64,
    records: BTreeMap<String, Tally>,
    episodes: BTreeMap<u64, Episode>,
}

impl Default for Ledger {
    fn default() -> Self {
        Self::new()
    }
}

fn check_id(id: &str) -> Result<(), InfluenceError> {
    if id.is_empty() || id.len() > MAX_ID_BYTES || id.chars().any(char::is_control) {
        return Err(InfluenceError::Invalid("id"));
    }
    Ok(())
}

fn weight_of(tally: &Tally) -> i64 {
    // |sum| <= 1000 * count, so |weight| < PPM; integer division truncates toward zero.
    tally.sum_permille * 1000 / (i64::from(tally.count) + PRIOR_OUTCOMES)
}

/// Scale a base relevance score by a weight into `[0.5, 1.5]` of itself (saturating).
/// For composing with scores such as [`crate::recall::Hit::score`].
pub fn boosted_score(base: u64, weight_ppm: i64) -> u64 {
    let factor = (PPM + weight_ppm.clamp(-PPM, PPM) / 2) as u128;
    let scaled = u128::from(base) * factor / PPM as u128;
    u64::try_from(scaled).unwrap_or(u64::MAX)
}

impl Ledger {
    pub fn new() -> Self {
        Self {
            version: LEDGER_VERSION,
            last_episode: 0,
            evicted_through: 0,
            records: BTreeMap::new(),
            episodes: BTreeMap::new(),
        }
    }

    pub fn last_episode(&self) -> u64 {
        self.last_episode
    }

    pub fn evicted_through(&self) -> u64 {
        self.evicted_through
    }

    pub fn tracked_records(&self) -> usize {
        self.records.len()
    }

    pub fn retained_episodes(&self) -> usize {
        self.episodes.len()
    }

    /// Weight of this exact record revision; `0` when unknown or another revision.
    pub fn weight_ppm(&self, id: &str, revision: u64) -> i64 {
        match self.records.get(id) {
            Some(tally) if tally.revision == revision => weight_of(tally),
            _ => 0,
        }
    }

    /// Re-order caller-authorized candidates without recording anything. Weight
    /// descending, then ID ascending. Duplicate or malformed candidates refuse.
    pub fn rank(&self, candidates: &[Candidate]) -> Result<Vec<Ranked>, InfluenceError> {
        if candidates.len() > MAX_SERVED_PER_EPISODE {
            return Err(InfluenceError::Limit("candidates"));
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut ranked = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            check_id(&candidate.id)?;
            if candidate.revision == 0 || !seen.insert(candidate.id.as_str()) {
                return Err(InfluenceError::Invalid("candidate"));
            }
            ranked.push(Ranked {
                id: candidate.id.clone(),
                revision: candidate.revision,
                weight_ppm: self.weight_ppm(&candidate.id, candidate.revision),
            });
        }
        ranked.sort_by(|a, b| {
            b.weight_ppm
                .cmp(&a.weight_ppm)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(ranked)
    }

    /// Compose weights with real [`crate::recall`] hits: scores are scaled by
    /// [`boosted_score`], then hits sort by score descending and ID ascending. Text and
    /// `chance_ppm` are copied unchanged and no hit is added or dropped. `revision_of`
    /// supplies the served revision of an ID (`None` means weight `0`).
    pub fn rerank_hits(
        &self,
        hits: &[crate::recall::Hit],
        revision_of: impl Fn(&str) -> Option<u64>,
    ) -> Vec<crate::recall::Hit> {
        let mut out: Vec<_> = hits
            .iter()
            .map(|hit| {
                let weight = revision_of(&hit.id).map_or(0, |r| self.weight_ppm(&hit.id, r));
                crate::recall::Hit {
                    score: boosted_score(hit.score, weight),
                    ..hit.clone()
                }
            })
            .collect();
        out.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.id.cmp(&b.id)));
        out
    }

    /// Rank `candidates` and bind exactly what was served to `episode`, so later
    /// feedback can only name these `(id, revision)` pairs. Atomic: on any error nothing
    /// changes, including no eviction.
    pub fn serve(
        &mut self,
        episode: u64,
        candidates: &[Candidate],
    ) -> Result<Vec<Ranked>, InfluenceError> {
        if candidates.is_empty() {
            return Err(InfluenceError::Invalid("candidates"));
        }
        if episode == 0 || episode <= self.last_episode {
            return Err(InfluenceError::EpisodeOrder);
        }
        let ranked = self.rank(candidates)?;
        let mut next = self.clone();
        let mut served = BTreeMap::new();
        for candidate in candidates {
            match next.records.get_mut(&candidate.id) {
                Some(tally) if candidate.revision < tally.revision => {
                    return Err(InfluenceError::Stale);
                }
                Some(tally) if candidate.revision > tally.revision => {
                    *tally = Tally {
                        revision: candidate.revision,
                        count: 0,
                        sum_permille: 0,
                    };
                }
                Some(_) => {}
                None => {
                    next.records.insert(
                        candidate.id.clone(),
                        Tally {
                            revision: candidate.revision,
                            count: 0,
                            sum_permille: 0,
                        },
                    );
                }
            }
            served.insert(candidate.id.clone(), candidate.revision);
        }
        next.episodes.insert(
            episode,
            Episode {
                served,
                outcomes: BTreeMap::new(),
            },
        );
        next.last_episode = episode;
        while next.episodes.len() > MAX_EPISODES {
            if let Some((oldest, _)) = next.episodes.pop_first() {
                next.evicted_through = oldest;
            }
        }
        next.prune_unreferenced();
        if next.records.len() > MAX_TRACKED_RECORDS {
            return Err(InfluenceError::Limit("records"));
        }
        next.check_bytes()?;
        *self = next;
        Ok(ranked)
    }

    /// Drop records with no folded outcome that no retained episode references. They
    /// carry no weight, and their episodes are gone, so nothing can later be replayed.
    fn prune_unreferenced(&mut self) {
        if self.records.len() <= MAX_TRACKED_RECORDS {
            return;
        }
        let referenced: std::collections::BTreeSet<&str> = self
            .episodes
            .values()
            .flat_map(|e| e.served.keys().map(String::as_str))
            .collect();
        let doomed: Vec<String> = self
            .records
            .iter()
            .filter(|(id, t)| t.count == 0 && !referenced.contains(id.as_str()))
            .map(|(id, _)| id.clone())
            .collect();
        for id in doomed {
            self.records.remove(&id);
        }
    }

    /// Query the index, rank the candidates by influence and bind them to `episode`.
    /// Index limits and refusals pass through; no candidates means no episode is consumed.
    pub fn recall(
        &mut self,
        index: &Index,
        episode: u64,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Ranked>, InfluenceError> {
        let candidates = index.query(query, limit)?;
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        self.serve(episode, &candidates)
    }

    /// Fold one outcome for a record exactly as served in `episode`. A repeat of the same
    /// score is an idempotent [`Feedback::Duplicate`]; a different score refuses.
    pub fn record_outcome(
        &mut self,
        episode: u64,
        id: &str,
        revision: u64,
        score_permille: i32,
    ) -> Result<Feedback, InfluenceError> {
        if !(MIN_SCORE_PERMILLE..=MAX_SCORE_PERMILLE).contains(&score_permille) {
            return Err(InfluenceError::ScoreRange);
        }
        let served = match self.episodes.get(&episode) {
            Some(found) => found,
            None if episode != 0 && episode <= self.evicted_through => {
                return Err(InfluenceError::Evicted);
            }
            None => return Err(InfluenceError::UnknownEpisode),
        };
        match served.served.get(id) {
            None => return Err(InfluenceError::NotServed),
            Some(&served_revision) if served_revision != revision => {
                return Err(InfluenceError::RevisionMismatch);
            }
            Some(_) => {}
        }
        if let Some(&previous) = served.outcomes.get(id) {
            return if previous == score_permille {
                Ok(Feedback::Duplicate)
            } else {
                Err(InfluenceError::Conflict)
            };
        }
        let tally = self.records.get(id).ok_or(InfluenceError::NotServed)?;
        if tally.revision != revision {
            return Err(InfluenceError::Stale);
        }
        if tally.count >= MAX_OUTCOMES_PER_RECORD {
            return Err(InfluenceError::Limit("outcomes"));
        }
        let mut next = self.clone();
        if let Some(tally) = next.records.get_mut(id) {
            tally.count += 1;
            tally.sum_permille += i64::from(score_permille);
        }
        if let Some(episode) = next.episodes.get_mut(&episode) {
            episode.outcomes.insert(id.to_owned(), score_permille);
        }
        next.check_bytes()?;
        *self = next;
        Ok(Feedback::Applied)
    }

    fn check_bytes(&self) -> Result<(), InfluenceError> {
        self.encode().map(drop)
    }

    /// Stable compact JSON; refuses past [`MAX_LEDGER_BYTES`].
    pub fn encode(&self) -> Result<Vec<u8>, InfluenceError> {
        struct Bounded(Vec<u8>);
        impl std::io::Write for Bounded {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                if self.0.len() + buf.len() > MAX_LEDGER_BYTES {
                    return Err(std::io::ErrorKind::OutOfMemory.into());
                }
                self.0.extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut out = Bounded(Vec::new());
        serde_json::to_writer(&mut out, self).map_err(|_| InfluenceError::Limit("bytes"))?;
        Ok(out.0)
    }

    /// Refuse malformed, noncanonical, inconsistent or oversized snapshots in full.
    pub fn decode(bytes: &[u8]) -> Result<Self, InfluenceError> {
        if bytes.len() > MAX_LEDGER_BYTES {
            return Err(InfluenceError::Limit("bytes"));
        }
        let snapshot: Snapshot =
            serde_json::from_slice(bytes).map_err(|_| InfluenceError::Invalid("snapshot"))?;
        let ledger = Self {
            version: snapshot.version,
            last_episode: snapshot.last_episode,
            evicted_through: snapshot.evicted_through,
            records: snapshot.records,
            episodes: snapshot.episodes,
        };
        ledger.validate()?;
        if ledger.encode()? != bytes {
            return Err(InfluenceError::Invalid("noncanonical"));
        }
        Ok(ledger)
    }

    fn validate(&self) -> Result<(), InfluenceError> {
        let bad = InfluenceError::Invalid("snapshot");
        if self.version != LEDGER_VERSION {
            return Err(bad);
        }
        if self.records.len() > MAX_TRACKED_RECORDS || self.episodes.len() > MAX_EPISODES {
            return Err(InfluenceError::Limit("snapshot"));
        }
        if self.evicted_through > self.last_episode {
            return Err(bad);
        }
        for (id, tally) in &self.records {
            check_id(id)?;
            let bound = i64::from(tally.count) * 1000;
            if tally.revision == 0
                || tally.count > MAX_OUTCOMES_PER_RECORD
                || !(-bound..=bound).contains(&tally.sum_permille)
            {
                return Err(bad);
            }
        }
        // Only retained outcomes for the current revision contribute to its tally.
        // Older revisions were reset when the newer revision was served.
        let mut retained: BTreeMap<&str, (u32, i64)> = BTreeMap::new();
        for (&number, episode) in &self.episodes {
            if number == 0
                || number <= self.evicted_through
                || number > self.last_episode
                || episode.served.is_empty()
                || episode.served.len() > MAX_SERVED_PER_EPISODE
            {
                return Err(bad);
            }
            for (id, &revision) in &episode.served {
                match self.records.get(id) {
                    Some(tally) if revision != 0 && revision <= tally.revision => {}
                    _ => return Err(bad),
                }
            }
            for (id, &score) in &episode.outcomes {
                let revision = episode.served.get(id).ok_or(bad.clone())?;
                if !(MIN_SCORE_PERMILLE..=MAX_SCORE_PERMILLE).contains(&score) {
                    return Err(bad);
                }
                if self.records.get(id).map(|t| t.revision) == Some(*revision) {
                    let entry = retained.entry(id.as_str()).or_default();
                    entry.0 += 1;
                    entry.1 += i64::from(score);
                }
            }
        }
        for (id, tally) in &self.records {
            let (count, sum) = retained.get(id.as_str()).copied().unwrap_or_default();
            let residual_count = tally.count.checked_sub(count).ok_or(bad.clone())?;
            // At most one outcome per record can come from each evicted episode.
            // Episode numbers may have gaps, so this is an upper bound, not a
            // claim that every number through the watermark was actually served.
            // Before any eviction it requires exact retained count and sum.
            if u64::from(residual_count) > self.evicted_through {
                return Err(bad);
            }
            let residual_sum = tally.sum_permille - sum;
            let bound = i64::from(residual_count) * i64::from(MAX_SCORE_PERMILLE);
            if !(-bound..=bound).contains(&residual_sum) {
                return Err(bad);
            }
        }
        Ok(())
    }

    /// FNV-1a over the canonical snapshot: replay equality, not a security hash.
    pub fn digest(&self) -> Result<u64, InfluenceError> {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for byte in self.encode()? {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
        Ok(hash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weight_is_bounded_and_damped() {
        let one = Tally {
            revision: 1,
            count: 1,
            sum_permille: 1000,
        };
        assert_eq!(weight_of(&one), 200_000);
        let max = Tally {
            revision: 1,
            count: MAX_OUTCOMES_PER_RECORD,
            sum_permille: -1000 * i64::from(MAX_OUTCOMES_PER_RECORD),
        };
        assert!(weight_of(&max) > -PPM);
    }

    #[test]
    fn boosted_score_saturates() {
        assert_eq!(boosted_score(1000, 0), 1000);
        assert_eq!(boosted_score(1000, PPM), 1500);
        assert_eq!(boosted_score(1000, -PPM), 500);
        assert_eq!(boosted_score(u64::MAX, PPM), u64::MAX);
        assert_eq!(boosted_score(1000, i64::MIN), 500);
    }
}
