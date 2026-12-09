//! Bounded, deterministic data only. Scope/capability/evidence labels grant no authority.
pub mod cache;
pub mod guest;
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
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Write {
    World { diff: WorldDiff },
    Skill { skill: Skill },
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
            Write::World { diff } => next.world.apply(diff)?,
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
        next.revision = next.revision.checked_add(1).ok_or(Error::Limit)?;
        next.validate()?;
        *self = next;
        Ok(())
    }
    fn validate(&self) -> Result<()> {
        require(self.version == 1 && self.skills.len() <= MAX_SKILLS)?;
        label(&self.coworld)?;
        self.world.validate()?;
        require(self.skills.windows(2).all(|s| s[0].id < s[1].id))?;
        for s in &self.skills {
            s.validate(&self.coworld)?;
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
                if !s.requires.iter().all(|c| capabilities.contains(c)) {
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
