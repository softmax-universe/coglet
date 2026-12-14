//! Opt-in, bounded, scope-checked skill bundle selection (HyperSkill / Skill Profile).
//!
//! Pure metadata over skills the guest already has installed. A catalog record is
//! data, never code and never authorization: selecting a bundle emits no action
//! and grants nothing; adapter grants and the routing/safety gates still decide
//! every effect. No catalog file means no scope checking (current behavior).
//! Selection is atomic: every member and every composite must admit the context
//! or the whole request is refused with the first deterministic reason.
use coglet_fast_loop::policy::hash;
use coglet_guest_rust::{Context, Host, HostError};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Installed (reviewed) configuration, never populated from a request or LLM reply.
pub const CATALOG_PATH: &str = "/code/live-skill-scope.json";
pub const MAX_CATALOG_BYTES: usize = 32 * 1024;
pub const MAX_NODES: usize = 64;
pub const MAX_EDGES: usize = 256;
pub const MAX_SET: usize = 16;
pub const MAX_NAME: usize = 64;
/// Hard ceilings: caller-supplied limits can only tighten these.
pub const MAX_DEPTH: usize = 16;
pub const MAX_WORK: usize = 2048;
pub const MAX_OUTPUT: usize = 64;
type Set = BTreeSet<String>;
type Result<T> = std::result::Result<T, HostError>;

/// Where a skill/composite is valid. `adapter_kinds` and `domain_tags` are
/// any-of (and mandatory); capabilities and preconditions are all-of; any
/// exclusion present in the context refuses.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub adapter_kinds: Set,
    pub domain_tags: Set,
    #[serde(default)]
    pub required_capabilities: Set,
    #[serde(default)]
    pub negative_exclusions: Set,
    #[serde(default)]
    pub preconditions: Set,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillRecord {
    /// Capsule revision this record describes; must equal the installed one.
    pub revision: u64,
    /// Revision a verifier attested; must equal `revision` or the record is unverified.
    pub verified_revision: Option<u64>,
    pub scope: Scope,
}

/// Ordered members: installed skills or other composites (a DAG; diamonds are fine).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Composite {
    pub members: Vec<String>,
    pub scope: Scope,
}

/// What the installed guest/adapters currently offer (declared by installers).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Env {
    pub adapter_kinds: Set,
    pub capabilities: Set,
    pub domain_tags: Set,
    /// Established precondition atoms.
    pub facts: Set,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub context: Env,
    pub skills: BTreeMap<String, SkillRecord>,
    #[serde(default)]
    pub composites: BTreeMap<String, Composite>,
}

/// Facts about installed skills, supplied by the caller (the router derives them).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    pub skills: Set,
    /// Installed revisions from the existing safety bindings; absent evidence refuses.
    pub revisions: Option<BTreeMap<String, u64>>,
    /// Installed skills currently withheld (set aside / memory unavailable).
    pub withheld: Set,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub max_depth: usize,
    pub max_work: usize,
    pub max_output: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_depth: 8,
            max_work: 512,
            max_output: 16,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bound {
    Depth,
    Work,
    Output,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    UnknownMember {
        id: String,
    },
    Cycle {
        path: Vec<String>,
    },
    Stale {
        id: String,
        catalog: u64,
        installed: Option<u64>,
    },
    Unverified {
        id: String,
    },
    Withheld {
        id: String,
    },
    NegativeMatch {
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
        id: String,
        atom: String,
    },
    Bound {
        limit: Bound,
    },
    /// Catalog present but oversize or malformed: fail closed.
    Catalog,
}

/// Members before the composites that need them, in declaration order, deduplicated.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bundle {
    pub root: String,
    pub skills: Vec<String>,
    pub composites: Vec<String>,
}

/// Replayable record of one selection (success or refusal) and its exact inputs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub catalog: String,
    pub installed: String,
    pub limits: Limits,
    pub root: String,
    pub outcome: std::result::Result<Bundle, Refusal>,
}
impl Snapshot {
    /// True only if the same inputs reproduce the recorded outcome byte-for-byte.
    pub fn replay(&self, catalog: &Catalog, installed: &Installed) -> Result<bool> {
        Ok(*self == catalog.snapshot(&self.root, installed, self.limits)?)
    }
}

fn digest<T: Serialize>(v: &T) -> Result<String> {
    hash(&serde_json::to_value(v).map_err(|_| HostError::InvalidArgument)?)
}
fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_NAME
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-' | b' '))
}
fn set_ok(s: &Set) -> bool {
    s.len() <= MAX_SET && s.iter().all(|t| name_ok(t))
}
fn env_ok(e: &Env) -> bool {
    [&e.adapter_kinds, &e.capabilities, &e.domain_tags, &e.facts]
        .into_iter()
        .all(set_ok)
}
fn scope_ok(s: &Scope) -> bool {
    !s.adapter_kinds.is_empty()
        && !s.domain_tags.is_empty()
        && [
            &s.adapter_kinds,
            &s.domain_tags,
            &s.required_capabilities,
            &s.negative_exclusions,
            &s.preconditions,
        ]
        .into_iter()
        .all(set_ok)
}

impl Catalog {
    /// `Ok(None)`: not configured (opt-in off). Oversize/invalid: fail closed.
    pub fn load<H: Host>(ctx: &mut Context<'_, H>) -> Result<Option<Self>> {
        let Some(bytes) = ctx.read_file_range(CATALOG_PATH, 0, MAX_CATALOG_BYTES + 1)? else {
            return Ok(None);
        };
        if bytes.len() > MAX_CATALOG_BYTES {
            return Err(HostError::ResourceExhausted);
        }
        let c: Self = serde_json::from_slice(&bytes).map_err(|_| HostError::InvalidArgument)?;
        c.validate()?;
        Ok(Some(c))
    }
    /// Structural bounds only. Dangling members and cycles are query-time refusals.
    pub fn validate(&self) -> Result<()> {
        let edges: usize = self.composites.values().map(|c| c.members.len()).sum();
        if self.skills.len() + self.composites.len() > MAX_NODES || edges > MAX_EDGES {
            return Err(HostError::ResourceExhausted);
        }
        let ids_ok = self
            .skills
            .keys()
            .chain(self.composites.keys())
            .all(|i| name_ok(i));
        let disjoint = self.skills.keys().all(|k| !self.composites.contains_key(k));
        let skills_ok = self
            .skills
            .values()
            .all(|r| r.revision > 0 && scope_ok(&r.scope));
        let composites_ok = self.composites.values().all(|c| {
            let unique: Set = c.members.iter().cloned().collect();
            !c.members.is_empty()
                && c.members.len() <= MAX_SET
                && unique.len() == c.members.len()
                && c.members.iter().all(|m| name_ok(m))
                && scope_ok(&c.scope)
        });
        if env_ok(&self.context) && ids_ok && disjoint && skills_ok && composites_ok {
            Ok(())
        } else {
            Err(HostError::InvalidArgument)
        }
    }
    /// Atomic: the whole bundle admits the context, or one deterministic refusal.
    pub fn select(
        &self,
        root: &str,
        installed: &Installed,
        limits: Limits,
    ) -> std::result::Result<Bundle, Refusal> {
        if self.validate().is_err() || !name_ok(root) {
            return Err(Refusal::Catalog);
        }
        let limits = Limits {
            max_depth: limits.max_depth.min(MAX_DEPTH),
            max_work: limits.max_work.min(MAX_WORK),
            max_output: limits.max_output.min(MAX_OUTPUT),
        };
        let mut walk = Walk {
            catalog: self,
            installed,
            limits,
            stack: vec![],
            done: BTreeSet::new(),
            work: 0,
            out: Bundle {
                root: root.into(),
                skills: vec![],
                composites: vec![],
            },
        };
        walk.visit(root, 0)?;
        Ok(walk.out)
    }
    pub fn snapshot(&self, root: &str, installed: &Installed, limits: Limits) -> Result<Snapshot> {
        Ok(Snapshot {
            catalog: digest(self)?,
            installed: digest(installed)?,
            limits,
            root: root.into(),
            outcome: self.select(root, installed, limits),
        })
    }
    fn admit(&self, id: &str, scope: &Scope) -> std::result::Result<(), Refusal> {
        let (c, id) = (&self.context, id.to_string());
        if let Some(token) = scope.negative_exclusions.iter().find(|t| {
            c.domain_tags.contains(*t)
                || c.adapter_kinds.contains(*t)
                || c.facts.contains(*t)
                || c.capabilities.contains(*t)
        }) {
            return Err(Refusal::NegativeMatch {
                id,
                token: token.clone(),
            });
        }
        if scope.adapter_kinds.is_disjoint(&c.adapter_kinds) {
            return Err(Refusal::AdapterMismatch { id });
        }
        if scope.domain_tags.is_disjoint(&c.domain_tags) {
            return Err(Refusal::DomainMismatch { id });
        }
        if let Some(capability) = scope
            .required_capabilities
            .difference(&c.capabilities)
            .next()
        {
            return Err(Refusal::MissingCapability {
                id,
                capability: capability.clone(),
            });
        }
        if let Some(atom) = scope.preconditions.difference(&c.facts).next() {
            return Err(Refusal::PreconditionUnmet {
                id,
                atom: atom.clone(),
            });
        }
        Ok(())
    }
}

struct Walk<'a> {
    catalog: &'a Catalog,
    installed: &'a Installed,
    limits: Limits,
    stack: Vec<&'a str>,
    done: Set,
    work: usize,
    out: Bundle,
}
impl<'a> Walk<'a> {
    fn tick(&mut self) -> std::result::Result<(), Refusal> {
        self.work += 1;
        if self.work > self.limits.max_work {
            return Err(Refusal::Bound { limit: Bound::Work });
        }
        Ok(())
    }
    fn push(&mut self, composite: Option<&str>, id: &str) -> std::result::Result<(), Refusal> {
        if self.done.contains(id) {
            return Ok(());
        }
        if self.out.skills.len() + self.out.composites.len() >= self.limits.max_output {
            return Err(Refusal::Bound {
                limit: Bound::Output,
            });
        }
        match composite {
            Some(_) => self.out.composites.push(id.into()),
            None => self.out.skills.push(id.into()),
        }
        Ok(())
    }
    fn visit(&mut self, id: &str, depth: usize) -> std::result::Result<(), Refusal> {
        self.tick()?;
        let catalog = self.catalog;
        if let Some(at) = self.stack.iter().position(|s| *s == id) {
            let mut path: Vec<String> = self.stack[at..].iter().map(|s| s.to_string()).collect();
            path.push(id.into());
            return Err(Refusal::Cycle { path });
        }
        // Walk every dependency path, including shared subtrees: deduplication
        // applies only to output. Skipping a completed node could hide a deeper
        // path through its descendants. The work ceiling bounds repeated walks.
        if depth > self.limits.max_depth {
            return Err(Refusal::Bound {
                limit: Bound::Depth,
            });
        }
        let unknown = || Refusal::UnknownMember { id: id.into() };
        if let Some(record) = catalog.skills.get(id) {
            if !self.installed.skills.contains(id) {
                return Err(unknown());
            }
            if record.verified_revision != Some(record.revision) {
                return Err(Refusal::Unverified { id: id.into() });
            }
            let installed = self
                .installed
                .revisions
                .as_ref()
                .and_then(|r| r.get(id))
                .copied();
            if installed != Some(record.revision) {
                return Err(Refusal::Stale {
                    id: id.into(),
                    catalog: record.revision,
                    installed,
                });
            }
            if self.installed.withheld.contains(id) {
                return Err(Refusal::Withheld { id: id.into() });
            }
            catalog.admit(id, &record.scope)?;
            self.push(None, id)?;
        } else if let Some((k, composite)) = catalog.composites.get_key_value(id) {
            catalog.admit(id, &composite.scope)?;
            self.stack.push(k.as_str());
            for member in &composite.members {
                self.tick()?;
                self.visit(member, depth + 1)?;
            }
            self.stack.pop();
            self.push(Some(id), id)?;
        } else {
            return Err(unknown());
        }
        self.done.insert(id.into());
        Ok(())
    }
}
