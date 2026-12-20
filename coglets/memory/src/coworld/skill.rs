use crate::coworld::world::{Item, Point};
use crate::coworld::{Result, bounded, label, require};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ParameterType {
    String,
    Integer,
    Number,
    Boolean,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ParameterSchema {
    pub properties: BTreeMap<String, ParameterType>,
    pub required: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Pass,
    Fail,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub run_id: String,
    pub verifier: String,
    pub artifact_sha256: String,
    pub outcome: Outcome,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BlueprintVoxel {
    pub at: Point,
    pub palette_index: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub output: Item,
    pub inputs: Vec<Item>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DataSkill {
    Blueprint {
        palette: Vec<String>,
        voxels: Vec<BlueprintVoxel>,
    },
    Palette {
        blocks: Vec<String>,
    },
    RecipeGraph {
        recipes: Vec<Recipe>,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "kind",
    content = "id",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Scope {
    General,
    Coworld(String),
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Skill {
    pub id: String,
    pub scope: Scope,
    pub description: String,
    pub parameters: ParameterSchema,
    pub requires: Vec<String>,
    pub evidence: Vec<Evidence>,
    /// A digest only, NOT a loader. Executable bytes go through Optimizer manage.patch.
    pub managed_code_sha256: Option<String>,
    pub data: Option<DataSkill>,
}
fn digest(s: &str) -> Result<()> {
    require(
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
    )
}
fn labels(values: &[String]) -> Result<()> {
    let mut seen = BTreeSet::new();
    for v in values {
        label(v)?;
        require(seen.insert(v))?;
    }
    Ok(())
}
impl Skill {
    pub(crate) fn passes(&self) -> usize {
        self.evidence
            .iter()
            .filter(|e| e.outcome == Outcome::Pass)
            .count()
    }
    pub(crate) fn validate(&self, coworld: &str) -> Result<()> {
        label(&self.id)?;
        require(
            matches!(&self.scope, Scope::General) || self.scope == Scope::Coworld(coworld.into()),
        )?;
        require(
            !self.description.trim().is_empty()
                && self.description.len() <= 256
                && !self.description.chars().any(char::is_control),
        )?;
        require(
            self.parameters.properties.len() <= 32
                && self.requires.len() <= 32
                && self.evidence.len() <= 32,
        )?;
        for key in self.parameters.properties.keys() {
            label(key)?;
        }
        labels(&self.parameters.required)?;
        require(
            self.parameters
                .required
                .iter()
                .all(|k| self.parameters.properties.contains_key(k)),
        )?;
        labels(&self.requires)?;
        let mut runs = BTreeSet::new();
        for e in &self.evidence {
            label(&e.run_id)?;
            label(&e.verifier)?;
            digest(&e.artifact_sha256)?;
            require(runs.insert(&e.run_id))?;
        }
        require(self.data.is_some() != self.managed_code_sha256.is_some())?;
        if let Some(code) = &self.managed_code_sha256 {
            digest(code)?;
        }
        if let Some(data) = &self.data {
            match data {
                DataSkill::Palette { blocks } => {
                    require(!blocks.is_empty() && blocks.len() <= 128)?;
                    labels(blocks)?;
                }
                DataSkill::Blueprint { palette, voxels } => {
                    require(
                        !palette.is_empty()
                            && palette.len() <= 128
                            && !voxels.is_empty()
                            && voxels.len() <= 2048,
                    )?;
                    labels(palette)?;
                    let mut points = BTreeSet::new();
                    for v in voxels {
                        require(v.palette_index < palette.len() && points.insert(v.at))?;
                    }
                }
                DataSkill::RecipeGraph { recipes } => {
                    require(!recipes.is_empty() && recipes.len() <= 128)?;
                    let mut outputs = BTreeSet::new();
                    for r in recipes {
                        label(&r.output.item)?;
                        require(
                            r.output.count > 0
                                && outputs.insert(&r.output.item)
                                && !r.inputs.is_empty()
                                && r.inputs.len() <= 32,
                        )?;
                        let mut inputs = BTreeSet::new();
                        for i in &r.inputs {
                            label(&i.item)?;
                            require(i.count > 0 && inputs.insert(&i.item))?;
                        }
                    }
                    // Topological elimination: external raw materials are leaves.
                    let mut ready = BTreeSet::new();
                    loop {
                        let before = ready.len();
                        for r in recipes {
                            if r.inputs
                                .iter()
                                .all(|i| !outputs.contains(&i.item) || ready.contains(&i.item))
                            {
                                ready.insert(&r.output.item);
                            }
                        }
                        if ready.len() == recipes.len() {
                            break;
                        }
                        require(ready.len() > before)?;
                    }
                }
            }
        }
        bounded(self, 48 * 1024)
    }
}
pub(crate) fn terms(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}
