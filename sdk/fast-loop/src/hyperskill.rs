//! HyperSkill: scope-profiled skill capsules and hyperedge bundle retrieval.
//!
//! Every capsule carries a typed [`ScopeProfile`]; a hyperedge links the precondition
//! atoms, required coglets/tools, ordered capsule ids and postcondition atoms of one
//! composite workflow. [`Store::retrieve`] answers a goal with coordinated bundles and
//! refuses, with typed reasons, any bundle whose capsules fall outside the current
//! [`ScopeContext`]. [`Store::inject`] applies the same gate to a single capsule.
//!
//! Pure data over a normalized relational layout ([`SCHEMA_SQL`], [`Tables`]); the
//! guest holds no database. The installer's local SQLite store maps 1:1 onto the
//! tables, and [`Store::from_tables`] re-validates every row, so stored rows are never
//! trusted. A record is metadata, never code or authorization: retrieval emits no
//! action and grants no capability. Edges must name the digest of the execution trace
//! that verified them, and capsule revisions are pinned per edge, so a revised capsule
//! makes its edges stale instead of silently reusing old evidence. Nothing here grows
//! the graph automatically.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_CAPSULES: usize = 256;
pub const MAX_EDGES: usize = 256;
pub const MAX_MEMBERS: usize = 8;
pub const MAX_SET: usize = 16;
pub const MAX_NAME: usize = 64;
pub const MAX_BUNDLES: usize = 16;
pub const MAX_REFUSED: usize = 64;

type Set = BTreeSet<String>;

/// Normalized layout the installer's SQLite store uses (one row per set element).
pub const SCHEMA_SQL: &str = "\
CREATE TABLE hs_capsule(id TEXT PRIMARY KEY, revision INTEGER NOT NULL CHECK(revision >= 0)) STRICT;
CREATE TABLE hs_capsule_scope(
  capsule_id TEXT NOT NULL REFERENCES hs_capsule(id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK(kind IN ('adapter_kind','capability','domain_tag','negative_exclusion')),
  value TEXT NOT NULL,
  PRIMARY KEY(capsule_id, kind, value)) STRICT;
CREATE TABLE hs_edge(id TEXT PRIMARY KEY, grounding TEXT NOT NULL) STRICT;
CREATE TABLE hs_edge_atom(
  edge_id TEXT NOT NULL REFERENCES hs_edge(id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK(kind IN ('precondition','postcondition')),
  atom TEXT NOT NULL,
  PRIMARY KEY(edge_id, kind, atom)) STRICT;
CREATE TABLE hs_edge_requirement(
  edge_id TEXT NOT NULL REFERENCES hs_edge(id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK(kind IN ('coglet','tool')),
  name TEXT NOT NULL,
  PRIMARY KEY(edge_id, kind, name)) STRICT;
CREATE TABLE hs_edge_member(
  edge_id TEXT NOT NULL REFERENCES hs_edge(id) ON DELETE CASCADE,
  position INTEGER NOT NULL CHECK(position >= 0),
  capsule_id TEXT NOT NULL REFERENCES hs_capsule(id),
  capsule_revision INTEGER NOT NULL CHECK(capsule_revision >= 0),
  PRIMARY KEY(edge_id, position),
  UNIQUE(edge_id, capsule_id)) STRICT;
";

/// Where a capsule is valid. `adapter_kinds` and `domain_tags` are any-of and
/// mandatory; `required_capabilities` are all-of; any exclusion present in the
/// context refuses.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScopeProfile {
    pub adapter_kinds: Set,
    pub required_capabilities: Set,
    pub domain_tags: Set,
    pub negative_exclusions: Set,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capsule {
    pub id: String,
    pub revision: u64,
    pub scope: ScopeProfile,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub capsule_id: String,
    /// Capsule revision the verifying trace ran against.
    pub revision: u64,
}

/// One composite workflow: a hyperedge over atoms, coglets/tools and ordered capsules.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edge {
    pub id: String,
    /// Lowercase hex SHA-256 of the execution trace that verified this workflow.
    pub grounding: String,
    pub preconditions: Set,
    pub coglets: Set,
    pub tools: Set,
    pub members: Vec<Member>,
    pub postconditions: Set,
}

/// What the current coglet/adapter offers. Exclusion tokens are matched against the
/// adapter kind, capabilities, domain tags, coglets and tools.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeContext {
    pub adapter_kind: String,
    pub capabilities: Set,
    pub domain_tags: Set,
    pub coglets: Set,
    pub tools: Set,
    /// Established precondition atoms.
    pub facts: Set,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Query {
    /// Postcondition atoms the task needs; an edge must provide all of them.
    pub wanted: Set,
    /// Clamped to `MAX_BUNDLES`.
    pub max_bundles: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    UnknownCapsule {
        id: String,
    },
    Stale {
        id: String,
        pinned: u64,
        current: u64,
    },
    Excluded {
        id: String,
        token: String,
    },
    AdapterMismatch {
        id: String,
    },
    DomainMismatch {
        id: String,
    },
    MissingCapability {
        id: String,
        capability: String,
    },
    PreconditionUnmet {
        atom: String,
    },
    MissingCoglet {
        name: String,
    },
    MissingTool {
        name: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bundle {
    pub edge: String,
    /// Ordered capsule ids to hand to the existing skill path.
    pub capsules: Vec<String>,
    pub postconditions: Set,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refused {
    pub edge: String,
    pub reason: Refusal,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Retrieval {
    pub bundles: Vec<Bundle>,
    pub refused: Vec<Refused>,
    /// More admissible bundles or refusals existed than the bounds allow.
    pub truncated: bool,
}

/// Replayable Skill Profile decision: inject one capsule into the current context.
///
/// `store` and `context` are SHA-256 hex of canonical JSON (tables / [`ScopeContext`]),
/// never authorization. `outcome` is the admitted capsule revision, or a typed refusal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InjectionSnapshot {
    pub store: String,
    pub context: String,
    pub id: String,
    pub outcome: Result<u64, Refusal>,
}
impl InjectionSnapshot {
    /// True only if the same store and context reproduce this recorded decision.
    pub fn replay(&self, store: &Store, ctx: &ScopeContext) -> Result<bool, serde_json::Error> {
        Ok(*self == store.inject_snapshot(ctx, &self.id)?)
    }
}

/// Rejected input, naming the first offending field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Invalid {
    Name(&'static str),
    Empty(&'static str),
    Bound(&'static str),
    Duplicate(String),
    Unknown(String),
    Stale(String),
    NotNewer(String),
    Grounding,
    Row(&'static str),
}

fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_NAME
        && s.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-' | b':')
        })
}
fn set_ok(set: &Set, field: &'static str, required: bool) -> Result<(), Invalid> {
    match set.len() {
        0 if required => Err(Invalid::Empty(field)),
        n if n > MAX_SET => Err(Invalid::Bound(field)),
        _ if set.iter().all(|s| name_ok(s)) => Ok(()),
        _ => Err(Invalid::Name(field)),
    }
}
fn hex64(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn digest_json<T: Serialize>(v: &T) -> Result<String, serde_json::Error> {
    Ok(sha256_hex(&serde_json::to_vec(v)?))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Store {
    capsules: BTreeMap<String, Capsule>,
    edges: BTreeMap<String, Edge>,
}

impl Store {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn capsule(&self, id: &str) -> Option<&Capsule> {
        self.capsules.get(id)
    }
    pub fn edge(&self, id: &str) -> Option<&Edge> {
        self.edges.get(id)
    }
    pub fn len(&self) -> (usize, usize) {
        (self.capsules.len(), self.edges.len())
    }

    /// Register a capsule, or replace one with a strictly newer revision. Edges that
    /// pin the old revision become stale and are refused until re-verified.
    pub fn put_capsule(&mut self, capsule: Capsule) -> Result<(), Invalid> {
        if !name_ok(&capsule.id) {
            return Err(Invalid::Name("capsule.id"));
        }
        let s = &capsule.scope;
        set_ok(&s.adapter_kinds, "adapter_kinds", true)?;
        set_ok(&s.domain_tags, "domain_tags", true)?;
        set_ok(&s.required_capabilities, "required_capabilities", false)?;
        set_ok(&s.negative_exclusions, "negative_exclusions", false)?;
        match self.capsules.get(&capsule.id) {
            Some(old) if capsule.revision <= old.revision => {
                return Err(Invalid::NotNewer(capsule.id));
            }
            None if self.capsules.len() >= MAX_CAPSULES => return Err(Invalid::Bound("capsules")),
            _ => {}
        }
        self.capsules.insert(capsule.id.clone(), capsule);
        Ok(())
    }

    /// Register a verified workflow. Members must exist at their pinned revision.
    pub fn add_edge(&mut self, edge: Edge) -> Result<(), Invalid> {
        self.insert_edge(edge, false)
    }

    /// `allow_stale` is for reloading stored rows: an edge that pins a superseded
    /// revision is valid history and stays refused at retrieval, not unloadable.
    fn insert_edge(&mut self, edge: Edge, allow_stale: bool) -> Result<(), Invalid> {
        if !name_ok(&edge.id) {
            return Err(Invalid::Name("edge.id"));
        }
        if self.edges.contains_key(&edge.id) {
            return Err(Invalid::Duplicate(edge.id));
        }
        if self.edges.len() >= MAX_EDGES {
            return Err(Invalid::Bound("edges"));
        }
        if !hex64(&edge.grounding) {
            return Err(Invalid::Grounding);
        }
        set_ok(&edge.preconditions, "preconditions", false)?;
        set_ok(&edge.postconditions, "postconditions", true)?;
        set_ok(&edge.coglets, "coglets", false)?;
        set_ok(&edge.tools, "tools", false)?;
        if edge.members.is_empty() {
            return Err(Invalid::Empty("members"));
        }
        if edge.members.len() > MAX_MEMBERS {
            return Err(Invalid::Bound("members"));
        }
        let mut seen = BTreeSet::new();
        for m in &edge.members {
            if !seen.insert(&m.capsule_id) {
                return Err(Invalid::Duplicate(m.capsule_id.clone()));
            }
            match self.capsules.get(&m.capsule_id) {
                None => return Err(Invalid::Unknown(m.capsule_id.clone())),
                Some(c)
                    if c.revision != m.revision && (!allow_stale || m.revision > c.revision) =>
                {
                    return Err(Invalid::Stale(m.capsule_id.clone()));
                }
                Some(_) => {}
            }
        }
        self.edges.insert(edge.id.clone(), edge);
        Ok(())
    }

    /// Scope gate for injecting one capsule into the current context.
    pub fn inject(&self, ctx: &ScopeContext, id: &str) -> Result<&Capsule, Refusal> {
        let capsule = self
            .capsules
            .get(id)
            .ok_or_else(|| Refusal::UnknownCapsule { id: id.into() })?;
        admit(capsule, ctx)?;
        Ok(capsule)
    }

    /// Canonical store digest: SHA-256 of [`Tables`] JSON. Metadata only.
    pub fn digest(&self) -> Result<String, serde_json::Error> {
        digest_json(&self.to_tables())
    }

    /// Record the Skill Profile inject decision against this store and context.
    pub fn inject_snapshot(
        &self,
        ctx: &ScopeContext,
        id: &str,
    ) -> Result<InjectionSnapshot, serde_json::Error> {
        Ok(InjectionSnapshot {
            store: self.digest()?,
            context: digest_json(ctx)?,
            id: id.into(),
            outcome: self.inject(ctx, id).map(|c| c.revision),
        })
    }

    /// Coordinated bundles whose postconditions cover `wanted` and whose every member,
    /// precondition and requirement fits `ctx`. Each edge is admitted atomically: one
    /// out-of-scope member refuses the whole bundle. Output is deterministic (fewest
    /// capsules first, then edge id) and bounded.
    pub fn retrieve(&self, ctx: &ScopeContext, query: &Query) -> Result<Retrieval, Invalid> {
        set_ok(&query.wanted, "wanted", true)?;
        let cap = query.max_bundles.clamp(1, MAX_BUNDLES);
        let mut out = Retrieval::default();
        let mut hits: Vec<&Edge> = self
            .edges
            .values()
            .filter(|e| query.wanted.is_subset(&e.postconditions))
            .collect();
        hits.sort_by_key(|e| (e.members.len(), &e.id));
        for edge in hits {
            match self.admit_edge(edge, ctx) {
                Ok(()) if out.bundles.len() < cap => out.bundles.push(Bundle {
                    edge: edge.id.clone(),
                    capsules: edge.members.iter().map(|m| m.capsule_id.clone()).collect(),
                    postconditions: edge.postconditions.clone(),
                }),
                Ok(()) => out.truncated = true,
                Err(reason) if out.refused.len() < MAX_REFUSED => out.refused.push(Refused {
                    edge: edge.id.clone(),
                    reason,
                }),
                Err(_) => out.truncated = true,
            }
        }
        Ok(out)
    }

    fn admit_edge(&self, edge: &Edge, ctx: &ScopeContext) -> Result<(), Refusal> {
        if let Some(atom) = edge.preconditions.difference(&ctx.facts).next() {
            return Err(Refusal::PreconditionUnmet { atom: atom.clone() });
        }
        if let Some(n) = edge.coglets.difference(&ctx.coglets).next() {
            return Err(Refusal::MissingCoglet { name: n.clone() });
        }
        if let Some(n) = edge.tools.difference(&ctx.tools).next() {
            return Err(Refusal::MissingTool { name: n.clone() });
        }
        for m in &edge.members {
            let capsule =
                self.capsules
                    .get(&m.capsule_id)
                    .ok_or_else(|| Refusal::UnknownCapsule {
                        id: m.capsule_id.clone(),
                    })?;
            if capsule.revision != m.revision {
                return Err(Refusal::Stale {
                    id: m.capsule_id.clone(),
                    pinned: m.revision,
                    current: capsule.revision,
                });
            }
            admit(capsule, ctx)?;
        }
        Ok(())
    }
}

fn admit(capsule: &Capsule, ctx: &ScopeContext) -> Result<(), Refusal> {
    let (id, s) = (capsule.id.clone(), &capsule.scope);
    let present = |t: &String| {
        *t == ctx.adapter_kind
            || [
                &ctx.capabilities,
                &ctx.domain_tags,
                &ctx.coglets,
                &ctx.tools,
            ]
            .iter()
            .any(|set| set.contains(t))
    };
    if let Some(token) = s.negative_exclusions.iter().find(|t| present(t)) {
        return Err(Refusal::Excluded {
            id,
            token: token.clone(),
        });
    }
    if !s.adapter_kinds.contains(&ctx.adapter_kind) {
        return Err(Refusal::AdapterMismatch { id });
    }
    if s.domain_tags.is_disjoint(&ctx.domain_tags) {
        return Err(Refusal::DomainMismatch { id });
    }
    if let Some(c) = s.required_capabilities.difference(&ctx.capabilities).next() {
        return Err(Refusal::MissingCapability {
            id,
            capability: c.clone(),
        });
    }
    Ok(())
}

/// One row per set element, matching [`SCHEMA_SQL`] column for column.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tables {
    /// `hs_capsule(id, revision)`.
    pub capsules: Vec<(String, u64)>,
    /// `hs_capsule_scope(capsule_id, kind, value)`.
    pub scope: Vec<(String, String, String)>,
    /// `hs_edge(id, grounding)`.
    pub edges: Vec<(String, String)>,
    /// `hs_edge_atom(edge_id, kind, atom)`.
    pub atoms: Vec<(String, String, String)>,
    /// `hs_edge_requirement(edge_id, kind, name)`.
    pub requirements: Vec<(String, String, String)>,
    /// `hs_edge_member(edge_id, position, capsule_id, capsule_revision)`.
    pub members: Vec<(String, u64, String, u64)>,
}

fn rows(owner: &str, kind: &str, set: &Set, out: &mut Vec<(String, String, String)>) {
    out.extend(set.iter().map(|v| (owner.into(), kind.into(), v.clone())));
}

impl Store {
    pub fn to_tables(&self) -> Tables {
        let mut t = Tables::default();
        for c in self.capsules.values() {
            t.capsules.push((c.id.clone(), c.revision));
            let s = &c.scope;
            rows(&c.id, "adapter_kind", &s.adapter_kinds, &mut t.scope);
            rows(&c.id, "capability", &s.required_capabilities, &mut t.scope);
            rows(&c.id, "domain_tag", &s.domain_tags, &mut t.scope);
            rows(
                &c.id,
                "negative_exclusion",
                &s.negative_exclusions,
                &mut t.scope,
            );
        }
        for e in self.edges.values() {
            t.edges.push((e.id.clone(), e.grounding.clone()));
            rows(&e.id, "precondition", &e.preconditions, &mut t.atoms);
            rows(&e.id, "postcondition", &e.postconditions, &mut t.atoms);
            rows(&e.id, "coglet", &e.coglets, &mut t.requirements);
            rows(&e.id, "tool", &e.tools, &mut t.requirements);
            for (i, m) in e.members.iter().enumerate() {
                t.members
                    .push((e.id.clone(), i as u64, m.capsule_id.clone(), m.revision));
            }
        }
        t
    }

    /// Rebuild from stored rows, applying every insertion check (edges pinning an
    /// older capsule revision load and stay stale; pins newer than the capsule do not). Dangling, duplicate,
    /// unknown-kind or gapped rows are rejected, never skipped.
    pub fn from_tables(tables: &Tables) -> Result<Self, Invalid> {
        let mut capsules: BTreeMap<&str, Capsule> = BTreeMap::new();
        for (id, revision) in &tables.capsules {
            let empty = Capsule {
                id: id.clone(),
                revision: *revision,
                scope: ScopeProfile::default(),
            };
            if capsules.insert(id, empty).is_some() {
                return Err(Invalid::Duplicate(id.clone()));
            }
        }
        for (id, kind, value) in &tables.scope {
            let s = &mut capsules
                .get_mut(id.as_str())
                .ok_or(Invalid::Row("scope"))?
                .scope;
            let set = match kind.as_str() {
                "adapter_kind" => &mut s.adapter_kinds,
                "capability" => &mut s.required_capabilities,
                "domain_tag" => &mut s.domain_tags,
                "negative_exclusion" => &mut s.negative_exclusions,
                _ => return Err(Invalid::Row("scope.kind")),
            };
            if !set.insert(value.clone()) {
                return Err(Invalid::Duplicate(value.clone()));
            }
        }
        let mut edges: BTreeMap<&str, Edge> = BTreeMap::new();
        for (id, grounding) in &tables.edges {
            let edge = Edge {
                id: id.clone(),
                grounding: grounding.clone(),
                preconditions: Set::new(),
                coglets: Set::new(),
                tools: Set::new(),
                members: Vec::new(),
                postconditions: Set::new(),
            };
            if edges.insert(id, edge).is_some() {
                return Err(Invalid::Duplicate(id.clone()));
            }
        }
        for (id, kind, atom) in &tables.atoms {
            let e = edges.get_mut(id.as_str()).ok_or(Invalid::Row("atom"))?;
            let set = match kind.as_str() {
                "precondition" => &mut e.preconditions,
                "postcondition" => &mut e.postconditions,
                _ => return Err(Invalid::Row("atom.kind")),
            };
            if !set.insert(atom.clone()) {
                return Err(Invalid::Duplicate(atom.clone()));
            }
        }
        for (id, kind, name) in &tables.requirements {
            let e = edges
                .get_mut(id.as_str())
                .ok_or(Invalid::Row("requirement"))?;
            let set = match kind.as_str() {
                "coglet" => &mut e.coglets,
                "tool" => &mut e.tools,
                _ => return Err(Invalid::Row("requirement.kind")),
            };
            if !set.insert(name.clone()) {
                return Err(Invalid::Duplicate(name.clone()));
            }
        }
        let mut ordered = tables.members.iter().collect::<Vec<_>>();
        ordered.sort_by_key(|(e, pos, ..)| (e.as_str(), *pos));
        for (id, pos, capsule_id, revision) in ordered {
            let e = edges.get_mut(id.as_str()).ok_or(Invalid::Row("member"))?;
            if *pos != e.members.len() as u64 {
                return Err(Invalid::Row("member.position"));
            }
            e.members.push(Member {
                capsule_id: capsule_id.clone(),
                revision: *revision,
            });
        }
        let mut store = Store::new();
        for capsule in capsules.into_values() {
            store.put_capsule(capsule)?;
        }
        for edge in edges.into_values() {
            store.insert_edge(edge, true)?;
        }
        Ok(store)
    }
}
