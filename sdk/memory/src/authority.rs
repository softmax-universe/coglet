//! Information-flow descriptors for derived memory: `(owner, scope, origins,
//! authority, sharing)` with Biba low-water-mark integrity and meet-of-audiences
//! confidentiality. Pure data and one pure function; no I/O, clock or ledger.
//!
//! Integrity: a derived note's authority is the MINIMUM of its sources', so a
//! summary of `Evidence` + `Policy` notes is `Evidence` and can never be lifted.
//! Confidentiality: a derived note is readable only by the INTERSECTION of the
//! sources' audiences (`owner` plus `sharing`), so a summary never widens access.
//! The deriver must itself be in every source audience, else the derivation is
//! refused (fail closed) rather than silently dropping the unreadable source.

use std::collections::BTreeSet;

use crate::MAX_ID_BYTES;
pub use crate::quarantine::Authority;
use crate::quarantine::MAX_PROVENANCE;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Limit,
    /// The deriver is not in some source's audience.
    Denied,
    /// Requested authority exceeds the sources' low-water mark.
    Promotion,
}

/// Immutable descriptor attached to every barrier-store version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Descriptor {
    owner: String,
    scope: String,
    origins: BTreeSet<String>,
    authority: Authority,
    sharing: BTreeSet<String>,
    derived: bool,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID_BYTES
}

impl Descriptor {
    /// A fresh, private (owner-only) descriptor whose single origin is `origin`.
    pub fn new(
        owner: &str,
        scope: &str,
        origin: &str,
        authority: Authority,
    ) -> Result<Self, Error> {
        if !valid_id(owner) || !valid_id(scope) || !valid_id(origin) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            owner: owner.to_owned(),
            scope: scope.to_owned(),
            origins: BTreeSet::from([origin.to_owned()]),
            authority,
            sharing: BTreeSet::new(),
            derived: false,
        })
    }

    /// Add `reader` to the sharing policy. The owner is always implicitly allowed.
    /// A derived descriptor's audience is fixed by its sources and cannot be widened.
    pub fn share_with(mut self, reader: &str) -> Result<Self, Error> {
        if self.derived {
            return Err(Error::Denied);
        }
        if !valid_id(reader) {
            return Err(Error::Invalid);
        }
        if !self.sharing.contains(reader) && self.sharing.len() == MAX_PROVENANCE {
            return Err(Error::Limit);
        }
        if reader != self.owner {
            self.sharing.insert(reader.to_owned());
        }
        Ok(self)
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }
    pub fn scope(&self) -> &str {
        &self.scope
    }
    pub fn origins(&self) -> &BTreeSet<String> {
        &self.origins
    }
    pub fn authority(&self) -> Authority {
        self.authority
    }
    pub fn sharing(&self) -> &BTreeSet<String> {
        &self.sharing
    }

    /// Fail-closed audience test: owner or an explicit sharing entry, nothing else.
    pub fn readable_by(&self, reader: &str) -> bool {
        self.owner == reader || self.sharing.contains(reader)
    }
}

/// Derive a descriptor for output computed by `deriver` from `sources`.
/// `requested` may only lower authority (or equal the low-water mark).
pub fn derive(
    deriver: &str,
    scope: &str,
    sources: &[&Descriptor],
    requested: Authority,
) -> Result<Descriptor, Error> {
    if !valid_id(deriver) || !valid_id(scope) || sources.is_empty() {
        return Err(Error::Invalid);
    }
    if sources.len() > MAX_PROVENANCE {
        return Err(Error::Limit);
    }
    if sources.iter().any(|s| !s.readable_by(deriver)) {
        return Err(Error::Denied);
    }
    let mut floor = Authority::Policy;
    let mut origins = BTreeSet::new();
    let mut audience: Option<BTreeSet<&str>> = None;
    for source in sources {
        floor = floor.min(source.authority);
        origins.extend(source.origins.iter().cloned());
        let this: BTreeSet<&str> = std::iter::once(source.owner.as_str())
            .chain(source.sharing.iter().map(String::as_str))
            .collect();
        audience = Some(match audience {
            None => this,
            Some(prev) => prev.intersection(&this).copied().collect(),
        });
    }
    if requested > floor {
        return Err(Error::Promotion);
    }
    if origins.len() > MAX_PROVENANCE {
        return Err(Error::Limit);
    }
    let sharing = audience
        .unwrap_or_default()
        .into_iter()
        .filter(|reader| *reader != deriver)
        .map(str::to_owned)
        .collect();
    Ok(Descriptor {
        owner: deriver.to_owned(),
        scope: scope.to_owned(),
        origins,
        authority: requested,
        sharing,
        derived: true,
    })
}
