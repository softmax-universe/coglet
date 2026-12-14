//! Sequence-pinned write-before-read barrier, fail-closed cross-owner reads, and a
//! deterministic attribution gate. In-process, deterministic, no clock/I/O.
//!
//! Writers `stage` a version (taking the next global sequence number) and later
//! `publish` it. Versions become visible strictly in sequence order: `head` only
//! advances over a contiguous published prefix, so a reader pinned to sequence `S`
//! either sees a state that includes EVERY write `<= S` or is refused with
//! [`Error::Behind`]. It is never handed pre-barrier (stale or torn) state. A
//! stalled writer is released with `abandon`, which skips its sequence number.
//!
//! Entities are namespaced by owner (`(owner, entity)`), so one owner can neither
//! overwrite nor probe another's entity names. Reads are checked against the latest
//! version's [`Descriptor`]: a reader that is neither the owner nor in its `sharing`
//! policy gets [`Error::Denied`], the same error as for an absent entity, so a
//! refusal does not reveal existence. A denied latest version never falls back to an
//! older readable one.
//!
//! The owner serializes access (e.g. `Arc<Mutex<Store>>`). Cloning a `Store` makes a
//! published-prefix snapshot (discarding pending writes) with a NEW identity: tickets issued
//! by the original are refused by the clone, so a reused sequence number cannot be
//! confused. A ticket that is neither published nor abandoned stalls the barrier,
//! bounded by [`MAX_PENDING`]; the owner must abandon it.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::authority::{self, Authority, Descriptor};
use crate::quarantine::MAX_PROVENANCE;
use crate::{MAX_ID_BYTES, MAX_RECORDS, MAX_TEXT_BYTES};

pub type Seq = u64;

/// Most staged-but-unpublished writes held at once.
pub const MAX_PENDING: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Limit,
    Exhausted,
    /// Missing, or not readable by this reader (deliberately indistinguishable).
    Denied,
    /// The pinned sequence is not yet fully published; retry later.
    Behind,
    /// Ticket already published/abandoned, or from another store.
    UnknownTicket,
    /// A derivation source changed after the pin it was read at.
    Stale,
    Authority(authority::Error),
}

impl From<authority::Error> for Error {
    fn from(e: authority::Error) -> Self {
        match e {
            authority::Error::Denied => Error::Denied,
            other => Error::Authority(other),
        }
    }
}

/// One immutable published version of an entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    seq: Seq,
    text: String,
    descriptor: Descriptor,
}

impl Version {
    pub fn seq(&self) -> Seq {
        self.seq
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }
}

/// Receipt for a staged write; consumed by `publish` or `abandon`.
#[derive(Debug)]
pub struct Ticket {
    seq: Seq,
    domain: Arc<()>,
}

impl Ticket {
    pub fn seq(&self) -> Seq {
        self.seq
    }
}

#[derive(Debug, Clone)]
struct Pending {
    entity: String,
    text: String,
    descriptor: Descriptor,
    ready: bool,
    skip: bool,
}

type Key = (String, String);

#[derive(Debug, Default)]
pub struct Store {
    last: Seq,
    head: Seq,
    versions: BTreeMap<Key, Vec<Version>>,
    pending: BTreeMap<Seq, Pending>,
    count: usize,
    domain: Arc<()>,
}

impl Clone for Store {
    fn clone(&self) -> Self {
        Self {
            last: self.head,
            head: self.head,
            versions: self.versions.clone(),
            pending: BTreeMap::new(),
            count: self.count,
            domain: Arc::new(()),
        }
    }
}

impl Store {
    /// Highest sequence such that every write `<=` it is published or abandoned.
    pub fn head(&self) -> Seq {
        self.head
    }

    /// Reserve the next sequence number. The write lands in the descriptor owner's
    /// own namespace.
    pub fn stage(
        &mut self,
        entity: &str,
        text: &str,
        descriptor: Descriptor,
    ) -> Result<Ticket, Error> {
        if entity.is_empty() || entity.len() > MAX_ID_BYTES || text.is_empty() {
            return Err(Error::Invalid);
        }
        if text.len() > MAX_TEXT_BYTES
            || self.pending.len() == MAX_PENDING
            || self.count + self.pending.len() == MAX_RECORDS
        {
            return Err(Error::Limit);
        }
        let seq = self.last.checked_add(1).ok_or(Error::Exhausted)?;
        self.last = seq;
        self.pending.insert(
            seq,
            Pending {
                entity: entity.to_owned(),
                text: text.to_owned(),
                descriptor,
                ready: false,
                skip: false,
            },
        );
        Ok(Ticket {
            seq,
            domain: self.domain.clone(),
        })
    }

    /// Mark the write ready, then advance `head` over the contiguous ready prefix.
    pub fn publish(&mut self, ticket: Ticket) -> Result<Seq, Error> {
        self.finish(ticket, false)
    }

    /// Release a stalled sequence number without ever making its text visible.
    pub fn abandon(&mut self, ticket: Ticket) -> Result<Seq, Error> {
        self.finish(ticket, true)
    }

    fn finish(&mut self, ticket: Ticket, skip: bool) -> Result<Seq, Error> {
        if !Arc::ptr_eq(&ticket.domain, &self.domain) {
            return Err(Error::UnknownTicket);
        }
        let slot = self
            .pending
            .get_mut(&ticket.seq)
            .ok_or(Error::UnknownTicket)?;
        if slot.ready {
            return Err(Error::UnknownTicket);
        }
        slot.ready = true;
        slot.skip = skip;
        while let Some(entry) = self.pending.first_entry() {
            if !entry.get().ready {
                break;
            }
            let (seq, p) = entry.remove_entry();
            if !p.skip {
                self.versions
                    .entry((p.descriptor.owner().to_owned(), p.entity))
                    .or_default()
                    .push(Version {
                        seq,
                        text: p.text,
                        descriptor: p.descriptor,
                    });
                self.count += 1;
            }
            self.head = seq;
        }
        Ok(ticket.seq)
    }

    /// Stage and publish in one step.
    pub fn write(
        &mut self,
        entity: &str,
        text: &str,
        descriptor: Descriptor,
    ) -> Result<Seq, Error> {
        let ticket = self.stage(entity, text, descriptor)?;
        self.publish(ticket)
    }

    /// Latest version of `owner`'s `entity` as of `pin`. Refuses with `Behind` until
    /// `head >= pin`.
    pub fn read(
        &self,
        reader: &str,
        owner: &str,
        entity: &str,
        pin: Seq,
    ) -> Result<&Version, Error> {
        if pin > self.head {
            return Err(Error::Behind);
        }
        let latest = self
            .versions
            .get(&(owner.to_owned(), entity.to_owned()))
            .and_then(|v| v.last())
            .ok_or(Error::Denied)?;
        if !latest.descriptor.readable_by(reader) {
            return Err(Error::Denied);
        }
        Ok(latest)
    }

    /// Derive a summary owned by `deriver` from sources read at `pin`. The new
    /// descriptor takes the minimum authority and the intersected audience of the
    /// sources (see [`authority::derive`]); an unreadable source refuses the whole
    /// derivation. Sources are `(owner, entity)` pairs. The caller computed `text`
    /// from the state at `pin`, so a source that changed after `pin` is `Stale`.
    #[allow(clippy::too_many_arguments)]
    pub fn derive(
        &mut self,
        deriver: &str,
        entity: &str,
        text: &str,
        scope: &str,
        sources: &[(&str, &str)],
        requested: Authority,
        pin: Seq,
    ) -> Result<Seq, Error> {
        if sources.len() > MAX_PROVENANCE {
            return Err(Error::Limit);
        }
        // A summary must not queue behind unseen writes that can change its sources.
        if !self.pending.is_empty() {
            return Err(Error::Behind);
        }
        let mut found = Vec::with_capacity(sources.len());
        for (owner, id) in sources {
            let v = self.read(deriver, owner, id, pin)?;
            if v.seq > pin {
                return Err(Error::Stale);
            }
            found.push(v.descriptor.clone());
        }
        let refs: Vec<&Descriptor> = found.iter().collect();
        let descriptor = authority::derive(deriver, scope, &refs, requested)?;
        self.write(entity, text, descriptor)
    }
}

/// Task scores (correct answers) for the treatment and each control arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Arms {
    /// No experience at all.
    pub baseline: u32,
    /// Real experience, persistence working.
    pub treatment: u32,
    /// Same-size history about non-target facts.
    pub sham: u32,
    /// Real experience with persistence blocked.
    pub blocked: u32,
    /// Process restarted: state dropped after the experience.
    pub restart: u32,
    /// State rolled back to its pre-experience snapshot.
    pub rollback: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Sham,
    Blocked,
    Restart,
    Rollback,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Promote,
    /// Treatment did not beat baseline by `margin`.
    NoGain,
    /// These controls still showed a gain, so the gain is not caused by the
    /// persisted experience.
    Confounded(Vec<Control>),
}

/// Promote only if the treatment gains at least `margin` (min 1) over baseline AND every
/// control stays within `tolerance` (capped below `margin`) of baseline.
pub fn attribute(arms: &Arms, margin: u32, tolerance: u32) -> Verdict {
    // Gains are differences, never `baseline + margin`, so nothing can saturate into
    // a false promote. A zero margin still demands a strictly positive gain, and a
    // control that reproduces the whole required gain is never within tolerance.
    let margin = margin.max(1);
    let tolerance = tolerance.min(margin - 1);
    if arms.treatment.saturating_sub(arms.baseline) < margin {
        return Verdict::NoGain;
    }
    let leaked: Vec<Control> = [
        (Control::Sham, arms.sham),
        (Control::Blocked, arms.blocked),
        (Control::Restart, arms.restart),
        (Control::Rollback, arms.rollback),
    ]
    .into_iter()
    .filter(|(_, score)| score.saturating_sub(arms.baseline) > tolerance)
    .map(|(c, _)| c)
    .collect();
    if leaked.is_empty() {
        Verdict::Promote
    } else {
        Verdict::Confounded(leaked)
    }
}
