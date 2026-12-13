//! Bounded, deterministic data only. Scope/capability/evidence labels grant no authority.
pub mod cache;
pub mod composition;
pub mod guest;
pub mod safety;
pub mod skill;
pub mod world;

use serde::{Deserialize, Serialize};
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
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Memory {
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
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Write {
    World { diff: WorldDiff },
    Skill { skill: Skill },
    Bundle { bundle: composition::Bundle },
    SkillProfile { profile: composition::SkillProfile },
    VerifiedWorld { diff: WorldDiff, receipt_id: String },
    SetAside { entry: safety::SetAside },
    AgentBlock { entry: safety::AgentBlock },
}
impl Memory {
    pub fn new(coworld: String) -> Result<Self> {
        label(&coworld)?;
        Ok(Self {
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
        })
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
    /// CAS and validate the complete result before publishing any changes.
    pub fn write(&mut self, coworld: &str, expected_revision: u64, write: Write) -> Result<()> {
        if coworld != self.coworld {
            return Err(Error::Scope);
        }
        if expected_revision != self.revision {
            return Err(Error::Conflict);
        }
        bounded(&write, 64 * 1024)?;
        let mut next = self.clone();
        match write {
            Write::World { diff } => {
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
        bounded(self, MAX_BYTES)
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
