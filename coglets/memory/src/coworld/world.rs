use crate::coworld::{Result, label, require};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Bounds {
    pub min: Point,
    pub max: Point,
}
impl Bounds {
    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.min.x
            && p.x <= self.max.x
            && p.y >= self.min.y
            && p.y <= self.max.y
            && p.z >= self.min.z
            && p.z <= self.max.z
    }
    pub(crate) fn validate(&self) -> Result<()> {
        require(self.min.x <= self.max.x && self.min.y <= self.max.y && self.min.z <= self.max.z)
    }
    pub(crate) fn near(&self, other: &Self, gap: i64) -> bool {
        [
            (self.min.x, self.max.x, other.min.x, other.max.x),
            (self.min.y, self.max.y, other.min.y, other.max.y),
            (self.min.z, self.max.z, other.min.z, other.max.z),
        ]
        .iter()
        .all(|&(a, b, c, d)| {
            i64::from(a) <= i64::from(d) + gap && i64::from(c) <= i64::from(b) + gap
        })
    }
    pub(crate) fn union(&self, other: &Self) -> Self {
        Self {
            min: Point {
                x: self.min.x.min(other.min.x),
                y: self.min.y.min(other.min.y),
                z: self.min.z.min(other.min.z),
            },
            max: Point {
                x: self.max.x.max(other.max.x),
                y: self.max.y.max(other.max.y),
                z: self.max.z.max(other.max.z),
            },
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Voxel {
    pub at: Point,
    pub block: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GroundPlane {
    pub y: i32,
    pub footprint: Bounds,
    pub support: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Structure {
    pub name: String,
    pub bounds: Bounds,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub item: String,
    pub count: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Container {
    pub name: String,
    pub at: Point,
    pub inventory: Vec<Item>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Landmark {
    pub name: String,
    pub at: Point,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct World {
    pub voxels: Vec<Voxel>,
    pub ground: Option<GroundPlane>,
    pub structures: Vec<Structure>,
    pub containers: Vec<Container>,
    pub landmarks: Vec<Landmark>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldDiff {
    pub voxels: Vec<Voxel>,
    /// None leaves the estimate unchanged; clear_ground explicitly forgets it.
    pub ground: Option<GroundPlane>,
    pub clear_ground: bool,
    pub structures: Vec<Structure>,
    pub remove_structures: Vec<String>,
    pub containers: Vec<Container>,
    pub remove_containers: Vec<String>,
    pub landmarks: Vec<Landmark>,
    pub remove_landmarks: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    content = "name",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Occupancy {
    Unknown,
    Air,
    Ground,
    Structure(String),
    Occupied,
}
fn names<'a>(values: impl Iterator<Item = &'a str>) -> Result<()> {
    let mut seen = BTreeSet::new();
    for name in values {
        label(name)?;
        require(seen.insert(name))?;
    }
    Ok(())
}
fn merge<T>(
    items: &mut Vec<T>,
    updates: Vec<T>,
    removes: Vec<String>,
    name: impl Fn(&T) -> &str,
) -> Result<()> {
    names(updates.iter().map(&name))?;
    names(removes.iter().map(String::as_str))?;
    require(!updates.iter().any(|v| removes.iter().any(|r| r == name(v))))?;
    items.retain(|v| {
        !removes.iter().any(|r| r == name(v)) && !updates.iter().any(|u| name(u) == name(v))
    });
    items.extend(updates);
    items.sort_by(|a, b| name(a).cmp(name(b)));
    Ok(())
}
impl World {
    /// Revision is checked by the guest; callers pin it across pages.
    pub fn page(&self, offset: usize, limit: usize) -> Result<serde_json::Value> {
        require(limit > 0 && limit <= 64)?;
        let total = self.voxels.len()
            + self.structures.len()
            + self.containers.len()
            + self.landmarks.len()
            + usize::from(self.ground.is_some());
        require(offset <= total)?;
        let records: Vec<_> = self
            .voxels
            .iter()
            .map(|v| serde_json::json!({"kind":"voxel","value":v}))
            .chain(
                self.ground
                    .iter()
                    .map(|v| serde_json::json!({"kind":"ground","value":v})),
            )
            .chain(
                self.structures
                    .iter()
                    .map(|v| serde_json::json!({"kind":"structure","value":v})),
            )
            .chain(
                self.containers
                    .iter()
                    .map(|v| serde_json::json!({"kind":"container","value":v})),
            )
            .chain(
                self.landmarks
                    .iter()
                    .map(|v| serde_json::json!({"kind":"landmark","value":v})),
            )
            .skip(offset)
            .take(limit)
            .collect();
        let end = offset + records.len();
        Ok(serde_json::json!({"records":records,"next_offset":(end < total).then_some(end)}))
    }
    pub(crate) fn validate(&self) -> Result<()> {
        require(
            self.voxels.len() <= 8192
                && self.structures.len() <= 128
                && self.containers.len() <= 128
                && self.landmarks.len() <= 128,
        )?;
        require(self.voxels.windows(2).all(|v| v[0].at < v[1].at))?;
        for v in &self.voxels {
            if let Some(b) = &v.block {
                label(b)?;
            }
        }
        if let Some(g) = &self.ground {
            g.footprint.validate()?;
            require(g.support >= 3 && g.footprint.min.y == g.y && g.footprint.max.y == g.y)?;
        }
        names(self.structures.iter().map(|s| s.name.as_str()))?;
        names(self.containers.iter().map(|s| s.name.as_str()))?;
        names(self.landmarks.iter().map(|s| s.name.as_str()))?;
        for s in &self.structures {
            s.bounds.validate()?;
        }
        for c in &self.containers {
            require(c.inventory.len() <= 128)?;
            names(c.inventory.iter().map(|i| i.item.as_str()))?;
            require(c.inventory.iter().all(|i| i.count > 0))?;
        }
        Ok(())
    }
    pub(crate) fn apply(&mut self, d: WorldDiff) -> Result<()> {
        require(d.voxels.len() <= 2048 && !(d.clear_ground && d.ground.is_some()))?;
        let mut seen = BTreeSet::new();
        for v in &d.voxels {
            require(seen.insert(v.at))?;
        }
        let mut cells: BTreeMap<_, _> = self
            .voxels
            .iter()
            .map(|v| (v.at, v.block.clone()))
            .collect();
        for v in d.voxels {
            cells.insert(v.at, v.block);
        }
        self.voxels = cells
            .into_iter()
            .map(|(at, block)| Voxel { at, block })
            .collect();
        if d.clear_ground {
            self.ground = None;
        }
        if d.ground.is_some() {
            self.ground = d.ground;
        }
        merge(
            &mut self.structures,
            d.structures,
            d.remove_structures,
            |s| &s.name,
        )?;
        merge(
            &mut self.containers,
            d.containers,
            d.remove_containers,
            |s| &s.name,
        )?;
        merge(&mut self.landmarks, d.landmarks, d.remove_landmarks, |s| {
            &s.name
        })?;
        self.validate()
    }
    pub fn occupancy(&self, p: Point) -> Occupancy {
        match self
            .voxels
            .binary_search_by_key(&p, |v| v.at)
            .ok()
            .map(|i| &self.voxels[i].block)
        {
            None => Occupancy::Unknown,
            Some(None) => Occupancy::Air,
            Some(Some(_)) => {
                if let Some(s) = self.structures.iter().find(|s| s.bounds.contains(p)) {
                    return Occupancy::Structure(s.name.clone());
                }
                if self.ground.as_ref().is_some_and(|g| {
                    p.y <= g.y
                        && p.x >= g.footprint.min.x
                        && p.x <= g.footprint.max.x
                        && p.z >= g.footprint.min.z
                        && p.z <= g.footprint.max.z
                }) {
                    return Occupancy::Ground;
                }
                Occupancy::Occupied
            }
        }
    }
    /// Candidate plane from topmost observed solid cells per column, excluding
    /// named structure footprints. Observation is not a guarantee of safe terrain.
    pub fn infer_ground(&self) -> Option<GroundPlane> {
        let mut columns = BTreeMap::new();
        for v in self.voxels.iter().filter(|v| v.block.is_some()) {
            if self.structures.iter().any(|s| {
                v.at.x >= s.bounds.min.x
                    && v.at.x <= s.bounds.max.x
                    && v.at.z >= s.bounds.min.z
                    && v.at.z <= s.bounds.max.z
            }) {
                continue;
            }
            columns
                .entry((v.at.x, v.at.z))
                .and_modify(|y: &mut i32| *y = (*y).max(v.at.y))
                .or_insert(v.at.y);
        }
        let mut counts = BTreeMap::new();
        for y in columns.values() {
            *counts.entry(*y).or_insert(0u32) += 1;
        }
        let (y, support) = counts
            .into_iter()
            .max_by_key(|(y, n)| (*n, std::cmp::Reverse(*y)))?;
        if support < 3 {
            return None;
        }
        let points: Vec<_> = columns
            .into_iter()
            .filter(|(_, h)| *h == y)
            .map(|((x, z), _)| Point { x, y, z })
            .collect();
        Some(GroundPlane {
            y,
            support,
            footprint: Bounds {
                min: Point {
                    x: points.iter().map(|p| p.x).min()?,
                    y,
                    z: points.iter().map(|p| p.z).min()?,
                },
                max: Point {
                    x: points.iter().map(|p| p.x).max()?,
                    y,
                    z: points.iter().map(|p| p.z).max()?,
                },
            },
        })
    }
}
