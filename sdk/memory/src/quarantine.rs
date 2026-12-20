//! Opt-in, bounded memory receipts with below-divider recall and low-water-mark
//! provenance. No wire/ABI, guest installation, host I/O or policy installer.
//!
//! The trusted embedding owner admits initial notes and must keep ONE
//! [`Revocations`] outside checkpoint/fork state for the lifetime of the memory
//! domain. Persisting that ledger durably and serializing writers is the owner's
//! responsibility. This in-process component does not authenticate external data
//! or replace the sole Store's authorization/publication checks (ADR-0048).
//! Checkpoints are opaque typed snapshots, not authority-bearing JSON imports.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::{
    MAX_CORPUS_BYTES, MAX_HITS, MAX_ID_BYTES, MAX_QUERY_BYTES, MAX_RECORDS, MAX_TEXT_BYTES, tokens,
};

pub const MAX_PROVENANCE: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Limit,
    Duplicate,
    Missing,
    Revoked,
    Promotion,
    ClockRegressed,
    Exhausted,
    WrongDomain,
}

/// Labels for admitted memory, NOT runtime permissions or executable policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Authority {
    Evidence,
    Policy,
}

type Scope = (String, String);

/// Immutable provenance binding, not an admission credential.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Binding {
    scope: Scope,
    epoch: u64,
}

impl Binding {
    pub fn owner(&self) -> &str {
        &self.scope.0
    }
    pub fn scope(&self) -> &str {
        &self.scope.1
    }
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
}

/// A generation-bound sharing receipt, bound to the issuing live ledger.
#[derive(Debug, Clone)]
pub struct Grant {
    binding: Binding,
    domain: Arc<()>,
}

/// Live owner state: intentionally neither Clone nor part of Checkpoint.
/// Never reconstruct/reset this ledger when restoring memory or replaying a fork.
#[derive(Debug, Default)]
pub struct Revocations {
    epochs: BTreeMap<Scope, u64>,
    domain: Arc<()>,
}

impl Revocations {
    /// Trusted owner admission, not an untrusted guest operation. A new grant
    /// after revocation does not refresh old notes or their inherited grants.
    pub fn grant(&mut self, owner: &str, scope: &str) -> Result<Grant, Error> {
        if !valid_id(owner) || !valid_id(scope) {
            return Err(Error::Invalid);
        }
        let key = (owner.to_owned(), scope.to_owned());
        if !self.epochs.contains_key(&key) && self.epochs.len() == MAX_RECORDS {
            return Err(Error::Limit);
        }
        let epoch = *self.epochs.entry(key.clone()).or_default();
        Ok(Grant {
            binding: Binding { scope: key, epoch },
            domain: self.domain.clone(),
        })
    }

    pub fn revoke(&mut self, owner: &str, scope: &str) -> Result<(), Error> {
        let epoch = self
            .epochs
            .get_mut(&(owner.to_owned(), scope.to_owned()))
            .ok_or(Error::Missing)?;
        *epoch = epoch.checked_add(1).ok_or(Error::Exhausted)?;
        Ok(())
    }

    fn authorize(&self, grants: &BTreeSet<Binding>) -> Result<(), Error> {
        if grants.is_empty()
            || grants
                .iter()
                .any(|g| self.epochs.get(&g.scope) != Some(&g.epoch))
        {
            return Err(Error::Revoked);
        }
        Ok(())
    }
}

/// Immutable dated receipt. Origins and grants cannot be dropped by compaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    id: String,
    text: String,
    authority: Authority,
    origins: BTreeSet<String>,
    grants: BTreeSet<Binding>,
    created_at: u64,
    superseded_at: Option<u64>,
}

impl Note {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn authority(&self) -> Authority {
        self.authority
    }
    pub fn origins(&self) -> &BTreeSet<String> {
        &self.origins
    }
    pub fn grants(&self) -> &BTreeSet<Binding> {
        &self.grants
    }
    pub fn created_at(&self) -> u64 {
        self.created_at
    }
    pub fn superseded_at(&self) -> Option<u64> {
        self.superseded_at
    }
}

/// Cloning/forking this snapshot copies notes ONLY, never revocation state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    domain: Arc<()>,
    notes: BTreeMap<String, Note>,
    step: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recall {
    Active,
    /// Conflict/deep recall: active hits above the divider, old receipts below.
    Deep,
}

/// Separate vectors are the reference divider; text cannot inject tier labels.
#[derive(Debug, PartialEq, Eq)]
pub struct View<'a> {
    pub active: Vec<&'a Note>,
    pub quarantine: Vec<&'a Note>,
}

/// Owns checkpointable notes but borrows the live, out-of-band ledger. Restore
/// cannot replace that ledger. All reads/derivations recheck its current epochs.
/// A returned view is borrowed, preventing revocation while that view is in use;
/// external publication still requires the embedding Store's fresh checks.
pub struct Memory<'a> {
    ledger: &'a mut Revocations,
    state: Checkpoint,
}

impl<'a> Memory<'a> {
    pub fn new(ledger: &'a mut Revocations) -> Self {
        Self {
            state: Checkpoint {
                domain: ledger.domain.clone(),
                notes: BTreeMap::new(),
                step: 0,
            },
            ledger,
        }
    }

    pub fn checkpoint(&self) -> Checkpoint {
        self.state.clone()
    }

    /// Trusted typed restore. Revoked receipts remain retained but unreadable.
    pub fn restore(&mut self, checkpoint: Checkpoint) -> Result<(), Error> {
        if !Arc::ptr_eq(&checkpoint.domain, &self.ledger.domain) {
            return Err(Error::WrongDomain);
        }
        self.state = checkpoint;
        Ok(())
    }

    pub fn revoke(&mut self, owner: &str, scope: &str) -> Result<(), Error> {
        self.ledger.revoke(owner, scope)
    }

    /// Trusted initial admission only. Untrusted observations must use Evidence.
    /// If superseding, the old receipt's complete provenance and lower authority
    /// are inherited, so replacing text cannot launder an Evidence note to Policy.
    #[allow(clippy::too_many_arguments)]
    pub fn write(
        &mut self,
        id: &str,
        text: &str,
        grant: &Grant,
        authority: Authority,
        step: u64,
        supersedes: Option<&str>,
    ) -> Result<(), Error> {
        if !Arc::ptr_eq(&grant.domain, &self.ledger.domain) {
            return Err(Error::WrongDomain);
        }
        let mut note = Note {
            id: id.to_owned(),
            text: text.to_owned(),
            authority,
            origins: BTreeSet::from([id.to_owned()]),
            grants: BTreeSet::from([grant.binding.clone()]),
            created_at: step,
            superseded_at: None,
        };
        if let Some(old) = supersedes {
            let old = self.read(old)?;
            if old.superseded_at.is_some() {
                return Err(Error::Invalid);
            }
            note.authority = note.authority.min(old.authority);
            note.origins.extend(old.origins.iter().cloned());
            note.grants.extend(old.grants.iter().cloned());
        }
        self.insert(note, step, supersedes)
    }

    /// LLM/compaction output inherits ALL sources, including quarantine sources.
    /// Caller-supplied text is not proof of authority. Raising the low-water mark
    /// refuses atomically; dropping a source requires a separate trusted admission,
    /// never an untrusted compaction operation.
    pub fn derive(
        &mut self,
        id: &str,
        text: &str,
        sources: &[&str],
        requested: Authority,
        step: u64,
    ) -> Result<(), Error> {
        if sources.is_empty() {
            return Err(Error::Invalid);
        }
        if sources.len() > MAX_PROVENANCE {
            return Err(Error::Limit);
        }
        let mut note = Note {
            id: id.to_owned(),
            text: text.to_owned(),
            authority: Authority::Policy,
            origins: BTreeSet::new(),
            grants: BTreeSet::new(),
            created_at: step,
            superseded_at: None,
        };
        for id in sources {
            let source = self.read(id)?;
            note.authority = note.authority.min(source.authority);
            note.origins.extend(source.origins.iter().cloned());
            note.grants.extend(source.grants.iter().cloned());
        }
        if requested > note.authority {
            return Err(Error::Promotion);
        }
        note.authority = requested;
        self.insert(note, step, None)
    }

    fn insert(&mut self, note: Note, step: u64, supersedes: Option<&str>) -> Result<(), Error> {
        if !valid_id(&note.id) || note.text.is_empty() {
            return Err(Error::Invalid);
        }
        if self.state.notes.contains_key(&note.id) {
            return Err(Error::Duplicate);
        }
        if step < self.state.step {
            return Err(Error::ClockRegressed);
        }
        if self.state.notes.len() == MAX_RECORDS
            || note.text.len() > MAX_TEXT_BYTES
            || self
                .state
                .notes
                .values()
                .map(|n| n.text.len())
                .sum::<usize>()
                + note.text.len()
                > MAX_CORPUS_BYTES
            || note.origins.len() > MAX_PROVENANCE
            || note.grants.len() > MAX_PROVENANCE
        {
            return Err(Error::Limit);
        }
        self.ledger.authorize(&note.grants)?;
        // All fallible work precedes mutation: superseded notes are never deleted.
        if let Some(id) = supersedes {
            self.state
                .notes
                .get_mut(id)
                .ok_or(Error::Missing)?
                .superseded_at = Some(step);
        }
        self.state.notes.insert(note.id.clone(), note);
        self.state.step = step;
        Ok(())
    }

    /// Explicit map/reload: does not hide a revocation behind a missing result.
    pub fn read(&self, id: &str) -> Result<&Note, Error> {
        let note = self.state.notes.get(id).ok_or(Error::Missing)?;
        self.ledger.authorize(&note.grants)?;
        Ok(note)
    }

    /// Deterministic token overlap, ID tie-break, bounded per-tier result count.
    /// Revoked notes are filtered before ranking; they cannot consume hit slots.
    pub fn recall(&self, text: &str, mode: Recall, limit: usize) -> Result<View<'_>, Error> {
        if text.len() > MAX_QUERY_BYTES {
            return Err(Error::Limit);
        }
        let wanted = tokens(text);
        let mut active = Vec::new();
        let mut quarantine = Vec::new();
        for note in self.state.notes.values() {
            if self.ledger.authorize(&note.grants).is_err() {
                continue;
            }
            let score = tokens(&note.text).intersection(&wanted).count();
            if score == 0 {
                continue;
            }
            if note.superseded_at.is_none() {
                active.push((score, note));
            } else if mode == Recall::Deep {
                quarantine.push((score, note));
            }
        }
        Ok(View {
            active: rank(active, limit),
            quarantine: rank(quarantine, limit),
        })
    }
}

fn rank(mut hits: Vec<(usize, &Note)>, limit: usize) -> Vec<&Note> {
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
    hits.into_iter()
        .take(limit.min(MAX_HITS))
        .map(|(_, n)| n)
        .collect()
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID_BYTES
}
