//! Bounded, deterministic data only. Scope/capability/evidence labels grant no authority.
pub mod cache;
pub mod composition;
#[cfg(feature = "database")]
pub mod database;
pub mod guest;
pub mod safety;
pub mod skill;
pub mod world;

pub use coglet_memory::belief;
use coglet_memory::belief::{Abstain, Batch, Ledger, Resolution};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use skill::Skill;
use world::{World, WorldDiff};

pub const MAX_BYTES: usize = 1024 * 1024;
pub const MAX_SKILLS: usize = 128;
pub const MAX_TOP_K: usize = 8;
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Limit,
    Conflict,
    Scope,
    TooLargeForUndo,
}
pub type Result<T> = std::result::Result<T, Error>;
pub(crate) fn require(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(Error::Invalid) }
}
pub(crate) fn label(s: &str) -> Result<()> {
    require(
        !s.is_empty()
            && s.len() <= 128
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-/".contains(&b)),
    )
}
pub(crate) fn bounded<T: Serialize>(v: &T, max: usize) -> Result<()> {
    if serde_json::to_vec(v).map_err(|_| Error::Invalid)?.len() > max {
        Err(Error::Limit)
    } else {
        Ok(())
    }
}
fn belief_err(e: belief::Error) -> Error {
    match e {
        belief::Error::Limit => Error::Limit,
        _ => Error::Invalid,
    }
}
/// Snapshot of the SDK ledger, omitted until the first committed transaction.
#[derive(Clone, Debug, Default, PartialEq)]
struct Beliefs(Ledger);
impl Serialize for Beliefs {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let bytes = self
            .0
            .snapshot()
            .map_err(|e| serde::ser::Error::custom(format!("{e:?}")))?;
        serde_json::from_slice::<serde_json::Value>(&bytes)
            .map_err(serde::ser::Error::custom)?
            .serialize(serializer)
    }
}
impl<'de> Deserialize<'de> for Beliefs {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let bytes = serde_json::to_vec(&value).map_err(serde::de::Error::custom)?;
        Ledger::reload(&bytes)
            .map(Self)
            .map_err(|e| serde::de::Error::custom(format!("{e:?}")))
    }
}
fn beliefs_omitted(b: &Beliefs) -> bool {
    b.0.observations().is_empty() && b.0.edges().is_empty()
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Memory {
    #[serde(skip)]
    sqlite: bool,
    version: u32,
    coworld: String,
    revision: u64,
    world: World,
    skills: Vec<Skill>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    bundles: Vec<composition::Bundle>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    skill_profiles: Vec<composition::SkillProfile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    set_aside: Vec<safety::SetAside>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    agent_blocks: Vec<safety::Attribution>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    receipt_id: Option<String>,
    #[serde(default, skip_serializing_if = "beliefs_omitted")]
    beliefs: Beliefs,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    owned_regions: Vec<safety::OwnedRegion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    undo: Vec<safety::UndoSnapshot>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Write {
    World {
        diff: WorldDiff,
    },
    Skill {
        skill: Skill,
    },
    Bundle {
        bundle: composition::Bundle,
    },
    SkillProfile {
        profile: composition::SkillProfile,
    },
    VerifiedWorld {
        diff: WorldDiff,
        receipt_id: String,
    },
    SetAside {
        entry: safety::SetAside,
    },
    AgentBlock {
        entry: safety::AgentBlock,
    },
    /// One region delta or up to 64 player cell deltas (single-cell bounds).
    RecordOwnership {
        regions: Vec<safety::OwnedRegion>,
    },
    /// Voxel-only build with an atomic before-image. Oversized scopes do not commit.
    ScopedWorld {
        scope_id: String,
        voxels: Vec<world::Voxel>,
    },
    /// Restore Memory observations only; this never actuates the physical world.
    Undo {
        scope_id: String,
    },
    /// Opt in by appending one SDK transaction; no sensor or provider calls.
    Beliefs {
        batch: Batch,
    },
}
impl Memory {
    pub fn new(coworld: String) -> Result<Self> {
        label(&coworld)?;
        Ok(Self {
            sqlite: false,
            version: 1,
            coworld,
            revision: 0,
            world: World::default(),
            skills: Vec::new(),
            bundles: Vec::new(),
            skill_profiles: Vec::new(),
            set_aside: Vec::new(),
            agent_blocks: Vec::new(),
            receipt_id: None,
            beliefs: Beliefs::default(),
            owned_regions: Vec::new(),
            undo: Vec::new(),
        })
    }
    /// Read-only SDK history; source/check labels are caller data, not authority.
    pub fn beliefs(&self) -> &Ledger {
        &self.beliefs.0
    }
    pub fn resolve_belief(
        &self,
        coworld: &str,
        entity: Option<&str>,
        predicate: &str,
        at: u64,
    ) -> Result<serde_json::Value> {
        if coworld != self.coworld {
            return Err(Error::Scope);
        }
        require(
            predicate.len() <= belief::MAX_ID_BYTES
                && entity.is_none_or(|s| s.len() <= belief::MAX_ID_BYTES),
        )?;
        Ok(match self.beliefs.0.resolve(entity, predicate, at) {
            Resolution::Belief(observations) => {
                serde_json::json!({"kind":"belief","observations":observations})
            }
            Resolution::Abstain(reason) => match reason {
                Abstain::IdentityRequired => {
                    serde_json::json!({"kind":"abstain","reason":"identity_required"})
                }
                Abstain::NoEvidence => serde_json::json!({"kind":"abstain","reason":"no_evidence"}),
                Abstain::Conflict(ids) => {
                    serde_json::json!({"kind":"abstain","reason":"conflict","ids":ids})
                }
            },
        })
    }
    pub fn belief_density(&self, coworld: &str, at: u64) -> Result<serde_json::Value> {
        if coworld != self.coworld {
            return Err(Error::Scope);
        }
        let density = self.beliefs.0.contradiction_density(at);
        Ok(serde_json::json!({"conflicting":density.conflicting,"active":density.active}))
    }
    pub fn coworld(&self) -> &str {
        &self.coworld
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn world(&self) -> &World {
        &self.world
    }
    pub fn skill(&self, id: &str) -> Option<&Skill> {
        self.skills.iter().find(|s| s.id == id)
    }
    pub fn set_aside(&self) -> &[safety::SetAside] {
        &self.set_aside
    }
    /// Admitted local host forwards this projection with its pinned memory identity.
    pub fn safety_snapshot(&self) -> serde_json::Value {
        serde_json::json!({"coworld":self.coworld,"revision":self.revision,"world":self.world,"set_aside":self.set_aside,"receipt_id":self.receipt_id})
    }
    /// Full bounded resnapshot, not an unbounded history. Reset tells overlays to
    /// discard old positions, including entries evicted by the retention bound.
    pub fn agent_blocks(&self) -> serde_json::Value {
        serde_json::json!({"channel":"softmax:agent_blocks","coworld":self.coworld,"revision":self.revision,"reset":true,"entries":self.agent_blocks})
    }
    /// Advisory and approximate: bounds select intersecting boxes, counts describe
    /// whole boxes. Byte-budgeted deterministic prefix; never an authorization gate.
    pub fn owner_summary(&self, bounds: &world::Bounds) -> Result<serde_json::Value> {
        bounds.validate()?;
        let matches: Vec<_> = self
            .owned_regions
            .iter()
            .filter(|r| r.bounds.near(bounds, 0))
            .collect();
        let mut value = serde_json::json!({"advisory":true,"regions":[],"omitted":matches.len()});
        for (i, region) in matches.iter().enumerate() {
            value["regions"]
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!(region));
            value["omitted"] = serde_json::json!(matches.len() - i - 1);
            if bounded(&value, 4095).is_err() {
                value["regions"].as_array_mut().unwrap().pop();
                value["omitted"] = serde_json::json!(matches.len() - i);
                break;
            }
        }
        Ok(value)
    }
    pub fn undo_snapshot(&self, scope_id: &str) -> Result<&safety::UndoSnapshot> {
        label(scope_id)?;
        self.undo
            .iter()
            .find(|s| s.scope_id == scope_id)
            .ok_or(Error::Invalid)
    }
    /// CAS and validate the complete result before publishing any changes.
    pub fn write(&mut self, coworld: &str, expected_revision: u64, write: Write) -> Result<()> {
        if coworld != self.coworld {
            return Err(Error::Scope);
        }
        if expected_revision != self.revision {
            return Err(Error::Conflict);
        }
        if !self.sqlite
            && matches!(&write, Write::ScopedWorld { voxels, .. } if voxels.len() > safety::MAX_UNDO_CELLS)
        {
            return Err(Error::TooLargeForUndo);
        }
        bounded(&write, 64 * 1024)?;
        let mut next = self.clone();
        match write {
            Write::RecordOwnership { regions } => safety::coalesce(
                &mut next.owned_regions,
                regions,
                if self.sqlite {
                    usize::MAX
                } else {
                    safety::MAX_OWNED_REGIONS
                },
            )?,
            Write::ScopedWorld { scope_id, voxels } => {
                label(&scope_id)?;
                let mut snapshot =
                    if let Some(i) = next.undo.iter().position(|s| s.scope_id == scope_id) {
                        next.undo.remove(i)
                    } else {
                        safety::UndoSnapshot {
                            scope_id,
                            cells: Vec::new(),
                        }
                    };
                let prior = snapshot.cells.len();
                for voxel in &voxels {
                    if snapshot.cells[..prior]
                        .binary_search_by_key(&voxel.at, |c| c.at)
                        .is_err()
                    {
                        snapshot.cells.push(safety::UndoCell {
                            at: voxel.at,
                            before: next
                                .world
                                .voxels
                                .binary_search_by_key(&voxel.at, |v| v.at)
                                .ok()
                                .map(|i| next.world.voxels[i].clone()),
                        });
                    }
                }
                snapshot.cells.sort_by_key(|c| c.at);
                snapshot.validate_with_mode(self.sqlite)?;
                next.undo
                    .retain(|s| !s.cells.iter().any(|c| voxels.iter().any(|v| v.at == c.at)));
                next.world.apply(WorldDiff {
                    voxels,
                    ..Default::default()
                })?;
                if next.undo.len() == safety::MAX_UNDO_SCOPES {
                    next.undo.remove(0);
                }
                next.undo.push(snapshot);
                next.receipt_id = None;
            }
            Write::Undo { scope_id } => {
                label(&scope_id)?;
                let i = next
                    .undo
                    .iter()
                    .position(|s| s.scope_id == scope_id)
                    .ok_or(Error::Invalid)?;
                let snapshot = next.undo.remove(i);
                next.undo.retain(|s| {
                    !s.cells
                        .iter()
                        .any(|c| snapshot.cells.binary_search_by_key(&c.at, |v| v.at).is_ok())
                });
                next.world.voxels.retain(|v| {
                    snapshot
                        .cells
                        .binary_search_by_key(&v.at, |c| c.at)
                        .is_err()
                });
                for cell in snapshot.cells {
                    if let Some(voxel) = cell.before {
                        next.world.voxels.push(voxel);
                    }
                }
                next.world.voxels.sort_by_key(|v| v.at);
                next.receipt_id = None;
            }
            Write::Beliefs { batch } => next.beliefs.0.append(batch).map_err(belief_err)?,
            Write::World { diff } => {
                next.undo.retain(|s| {
                    !s.cells
                        .iter()
                        .any(|c| diff.voxels.iter().any(|v| v.at == c.at))
                });
                next.world.apply(diff)?;
                next.receipt_id = None;
            }
            Write::VerifiedWorld { diff, receipt_id } => {
                require(
                    receipt_id.len() == 32
                        && receipt_id
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                )?;
                next.undo.retain(|s| {
                    !s.cells
                        .iter()
                        .any(|c| diff.voxels.iter().any(|v| v.at == c.at))
                });
                next.world.apply(diff)?;
                next.receipt_id = Some(receipt_id);
            }
            Write::SetAside { entry } => {
                entry.validate()?;
                if let Some(old) = next
                    .set_aside
                    .iter_mut()
                    .find(|s| s.skill_id == entry.skill_id && s.version == entry.version)
                {
                    *old = entry;
                } else {
                    require(next.set_aside.len() < MAX_SKILLS)?;
                    next.set_aside.push(entry);
                }
            }
            Write::AgentBlock { entry } => {
                entry.validate()?;
                require(
                    next.receipt_id.as_deref() == Some(&entry.receipt_id)
                        && next
                            .world
                            .voxels
                            .iter()
                            .any(|v| v.at == entry.at && v.block == entry.block),
                )?;
                next.agent_blocks.retain(|a| a.entry.at != entry.at);
                if next.agent_blocks.len() == safety::MAX_AGENT_BLOCKS {
                    next.agent_blocks.remove(0);
                }
                next.agent_blocks.push(safety::Attribution {
                    revision: self.revision.checked_add(1).ok_or(Error::Limit)?,
                    entry,
                });
            }
            Write::Bundle { bundle } => {
                bundle.validate()?;
                require(bundle.members.iter().all(|id| next.skill(id).is_some()))?;
                if let Some(old) = next.bundles.iter_mut().find(|b| b.id == bundle.id) {
                    *old = bundle;
                } else {
                    next.bundles.push(bundle);
                }
                next.bundles.sort_by(|a, b| a.id.cmp(&b.id));
            }
            Write::SkillProfile { profile } => {
                label(&profile.skill_id)?;
                profile.scope_profile.validate()?;
                require(next.skill(&profile.skill_id).is_some())?;
                if let Some(old) = next
                    .skill_profiles
                    .iter_mut()
                    .find(|p| p.skill_id == profile.skill_id)
                {
                    *old = profile;
                } else {
                    next.skill_profiles.push(profile);
                }
                next.skill_profiles
                    .sort_by(|a, b| a.skill_id.cmp(&b.skill_id));
            }
            Write::Skill { skill } => {
                skill.validate(&self.coworld)?;
                if let Some(old) = next.skills.iter_mut().find(|s| s.id == skill.id) {
                    *old = skill;
                } else {
                    next.skills.push(skill);
                }
                next.skills.sort_by(|a, b| a.id.cmp(&b.id));
            }
        }
        // Any authoritative removal/replacement invalidates stale overlay ownership.
        next.agent_blocks.retain(|a| {
            next.world
                .voxels
                .iter()
                .any(|v| v.at == a.entry.at && v.block == a.entry.block)
        });
        next.revision = next.revision.checked_add(1).ok_or(Error::Limit)?;
        next.validate()?;
        *self = next;
        Ok(())
    }
    fn validate(&self) -> Result<()> {
        require(self.version == 1 && self.skills.len() <= MAX_SKILLS)?;
        label(&self.coworld)?;
        self.world.validate()?;
        require(
            self.set_aside.len() <= MAX_SKILLS
                && self.agent_blocks.len() <= safety::MAX_AGENT_BLOCKS,
        )?;
        require(
            (self.sqlite || self.owned_regions.len() <= safety::MAX_OWNED_REGIONS)
                && self.undo.len() <= safety::MAX_UNDO_SCOPES,
        )?;
        for region in &self.owned_regions {
            region.validate()?;
        }
        let mut scopes = std::collections::BTreeSet::new();
        for snapshot in &self.undo {
            snapshot.validate_with_mode(self.sqlite)?;
            require(scopes.insert(&snapshot.scope_id))?;
        }
        for entry in &self.set_aside {
            entry.validate()?;
        }
        for entry in &self.agent_blocks {
            entry.entry.validate()?;
        }
        require(self.skills.windows(2).all(|s| s[0].id < s[1].id))?;
        for s in &self.skills {
            s.validate(&self.coworld)?;
        }
        require(
            self.bundles.len() <= composition::MAX_BUNDLES
                && self.skill_profiles.len() <= MAX_SKILLS,
        )?;
        require(self.bundles.windows(2).all(|b| b[0].id < b[1].id))?;
        require(
            self.skill_profiles
                .windows(2)
                .all(|p| p[0].skill_id < p[1].skill_id),
        )?;
        for bundle in &self.bundles {
            bundle.validate()?;
            require(bundle.members.iter().all(|id| self.skill(id).is_some()))?;
            // Validate the aggregate on every write, including member replacement.
            // Do not consult eligibility: an ineligible bundle may become eligible later.
            let resolved = composition::ResolvedBundle {
                bundle: bundle.clone(),
                skills: bundle
                    .members
                    .iter()
                    .map(|id| self.skill(id).unwrap().clone())
                    .collect(),
            };
            bounded(&resolved, composition::MAX_RESOLVED_BYTES)?;
        }
        for profile in &self.skill_profiles {
            label(&profile.skill_id)?;
            profile.scope_profile.validate()?;
            require(self.skill(&profile.skill_id).is_some())?;
        }
        if !self.sqlite {
            bounded(self, MAX_BYTES)?;
        }
        Ok(())
    }
    pub fn encode(&self) -> Result<Vec<u8>> {
        self.validate()?;
        serde_json::to_vec(self).map_err(|_| Error::Invalid)
    }
    pub fn decode(bytes: &[u8], coworld: &str) -> Result<Self> {
        if bytes.len() > MAX_BYTES {
            return Err(Error::Limit);
        }
        let memory: Self = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
        if memory.coworld != coworld {
            return Err(Error::Scope);
        }
        memory.validate()?;
        require(memory.encode()? == bytes)?;
        Ok(memory)
    }
    /// Resolve one complete ordered bundle or refuse; never return partial members.
    /// Context labels are supplied by the trusted local caller and grant nothing.
    pub fn bundle(
        &self,
        coworld: &str,
        id: &str,
        context: &composition::BundleContext,
    ) -> Result<composition::ResolvedBundle> {
        if coworld != self.coworld {
            return Err(Error::Scope);
        }
        label(id)?;
        context.validate()?;
        let bundle = self
            .bundles
            .iter()
            .find(|b| b.id == id)
            .ok_or(Error::Invalid)?;
        require(
            bundle.scope_profile.eligible(context)
                && bundle
                    .preconditions
                    .iter()
                    .all(|v| context.preconditions.contains(v)),
        )?;
        let mut skills = Vec::new();
        for id in &bundle.members {
            let skill = self.skill(id).ok_or(Error::Invalid)?;
            require(
                !self.set_aside.iter().any(|s| s.skill_id == *id)
                    && skill
                        .requires
                        .iter()
                        .all(|v| context.capabilities.contains(v))
                    && self
                        .skill_profiles
                        .iter()
                        .find(|p| p.skill_id == *id)
                        .is_none_or(|p| p.scope_profile.eligible(context)),
            )?;
            skills.push(skill.clone());
        }
        Ok(composition::ResolvedBundle {
            bundle: bundle.clone(),
            skills,
        })
    }
    /// Caller supplies CURRENT admitted capability set, never a skill's own claims.
    /// Retrieval is not actuation or an authorization decision.
    pub fn retrieve(
        &self,
        coworld: &str,
        intent: &str,
        capabilities: &[String],
        k: usize,
    ) -> Result<Vec<Skill>> {
        if coworld != self.coworld {
            return Err(Error::Scope);
        }
        require(k > 0 && k <= MAX_TOP_K && intent.len() <= 1024 && capabilities.len() <= 64)?;
        for cap in capabilities {
            label(cap)?;
        }
        let terms = skill::terms(intent);
        require(!terms.is_empty())?;
        let mut hits: Vec<_> = self
            .skills
            .iter()
            .filter_map(|s| {
                if self.set_aside.iter().any(|entry| entry.skill_id == s.id)
                    || !s.requires.iter().all(|c| capabilities.contains(c))
                {
                    return None;
                }
                let text = skill::terms(&format!("{} {}", s.id, s.description));
                let score = terms.intersection(&text).count();
                (score > 0).then_some((score, s.passes(), s))
            })
            .collect();
        hits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.id.cmp(&b.2.id)));
        Ok(hits
            .into_iter()
            .take(k)
            .map(|(_, _, s)| s.clone())
            .collect())
    }
}
