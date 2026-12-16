//! Data-only safety registry and bounded spatial overlay projection.
use super::{
    Error, Result, bounded, label, require,
    world::{Bounds, Item, Point, Voxel},
};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SetAside {
    pub skill_id: String,
    pub version: u64,
    pub reason: String,
    pub set_aside_at: u64,
    pub rollback_version: Option<u64>,
}
impl SetAside {
    pub fn validate(&self) -> Result<()> {
        label(&self.skill_id)?;
        require(
            self.version > 0
                && !self.reason.trim().is_empty()
                && self.reason.len() <= 256
                && self
                    .rollback_version
                    .is_none_or(|v| v > 0 && v < self.version),
        )
    }
}
pub const MAX_AGENT_BLOCKS: usize = 256;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AgentBlock {
    pub agent: String,
    pub at: Point,
    pub block: Option<String>,
    pub receipt_id: String,
}
impl AgentBlock {
    pub fn validate(&self) -> Result<()> {
        label(&self.agent)?;
        require(
            self.receipt_id.len() == 32
                && self
                    .receipt_id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        )?;
        if let Some(block) = &self.block {
            label(block)?;
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Attribution {
    pub revision: u64,
    pub entry: AgentBlock,
}

pub const MAX_OWNED_REGIONS: usize = 128;
pub const MAX_OWNERSHIP_DELTAS: usize = 64;
pub const MAX_MATERIALS: usize = 8;
/// Approximate, caller-reported provenance, never permission to edit or a veto.
/// Counts are additive observations, not an exact census of the bounding box.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct OwnedRegion {
    pub owner: String,
    pub bounds: Bounds,
    pub materials: Vec<Item>,
}
impl OwnedRegion {
    pub(crate) fn validate(&self) -> Result<()> {
        label(&self.owner)?;
        self.bounds.validate()?;
        require(self.materials.len() <= MAX_MATERIALS)?;
        let mut seen = std::collections::BTreeSet::new();
        for item in &self.materials {
            label(&item.item)?;
            require(item.count > 0 && seen.insert(&item.item))?;
        }
        Ok(())
    }
    fn normalize(&mut self) {
        self.materials
            .sort_by(|a, b| b.count.cmp(&a.count).then(a.item.cmp(&b.item)));
        self.materials.truncate(MAX_MATERIALS);
    }
}
pub(super) fn region_key(r: &OwnedRegion) -> (&str, Point, Point) {
    (&r.owner, r.bounds.min, r.bounds.max)
}
pub(super) fn validate_ownership_deltas(deltas: &[OwnedRegion]) -> Result<()> {
    require(!deltas.is_empty() && deltas.len() <= MAX_OWNERSHIP_DELTAS)?;
    for delta in deltas {
        delta.validate()?;
    }
    Ok(())
}

/// Sort first, then restart after each union: bridge boxes reach a fixed point.
/// i64 gap arithmetic handles extreme i32 coordinates without overflow.
pub(crate) fn coalesce(
    regions: &mut Vec<OwnedRegion>,
    deltas: Vec<OwnedRegion>,
    limit: usize,
) -> Result<()> {
    validate_ownership_deltas(&deltas)?;
    regions.extend(deltas);
    for region in regions.iter_mut() {
        region.normalize();
    }
    regions.sort_by(|a, b| {
        region_key(a).cmp(&region_key(b)).then_with(|| {
            serde_json::to_vec(&a.materials)
                .unwrap()
                .cmp(&serde_json::to_vec(&b.materials).unwrap())
        })
    });
    loop {
        let pair = (0..regions.len()).find_map(|i| {
            (i + 1..regions.len())
                .take_while(|&j| regions[i].owner == regions[j].owner)
                .find(|&j| regions[i].bounds.near(&regions[j].bounds, 2))
                .map(|j| (i, j))
        });
        let Some((i, j)) = pair else {
            break;
        };
        let other = regions.remove(j);
        let region = &mut regions[i];
        region.bounds = region.bounds.union(&other.bounds);
        let mut counts = std::collections::BTreeMap::<String, u32>::new();
        for item in region.materials.iter().chain(&other.materials) {
            let count = counts.entry(item.item.clone()).or_default();
            *count = count.saturating_add(item.count);
        }
        region.materials = counts
            .into_iter()
            .map(|(item, count)| Item { item, count })
            .collect();
        // Keep all counts until this batch reaches its spatial fixed point.
        regions.sort_by(|a, b| region_key(a).cmp(&region_key(b)));
    }
    for region in regions.iter_mut() {
        region.normalize();
    }
    if regions.len() > limit {
        return Err(Error::Limit);
    }
    Ok(())
}

pub const MAX_UNDO_SCOPES: usize = 8;
pub const MAX_UNDO_CELLS: usize = 96;
pub const MAX_UNDO_BYTES: usize = 16 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct UndoCell {
    pub at: Point,
    /// None means unknown (no voxel record), unlike a known air Voxel.
    pub before: Option<Voxel>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct UndoSnapshot {
    pub scope_id: String,
    pub cells: Vec<UndoCell>,
}
impl UndoSnapshot {
    pub(crate) fn validate_with_mode(&self, sqlite: bool) -> Result<()> {
        label(&self.scope_id)?;
        if !sqlite && (self.cells.len() > MAX_UNDO_CELLS || bounded(self, MAX_UNDO_BYTES).is_err())
        {
            return Err(Error::TooLargeForUndo);
        }
        require(!self.cells.is_empty() && self.cells.windows(2).all(|c| c[0].at < c[1].at))?;
        for cell in &self.cells {
            if let Some(voxel) = &cell.before {
                require(voxel.at == cell.at)?;
                if let Some(block) = &voxel.block {
                    label(block)?;
                }
            }
        }
        Ok(())
    }
}
