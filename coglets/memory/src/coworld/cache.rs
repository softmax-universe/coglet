//! In-process Fast Loop cache. No I/O, async callbacks or remote miss handlers.
use crate::coworld::world::{Occupancy, Point};
use crate::coworld::{Error, Memory, Result};
use std::collections::BTreeMap;

pub struct LocalCache {
    coworld: String,
    snapshot: Option<Memory>,
    cells: BTreeMap<Point, Occupancy>,
}
impl LocalCache {
    pub fn new(coworld: String) -> Result<Self> {
        crate::coworld::label(&coworld)?;
        Ok(Self {
            coworld,
            snapshot: None,
            cells: BTreeMap::new(),
        })
    }
    /// Install only a currently authorized, committed local snapshot, outside the
    /// reflex path. Labels/revisions cannot prove commit, freshness or authority.
    pub fn install(&mut self, bytes: &[u8]) -> Result<()> {
        let result = Memory::decode(bytes, &self.coworld).and_then(|next| {
            if let Some(old) = &self.snapshot
                && (next.revision() < old.revision()
                    || (next.revision() == old.revision() && &next != old))
            {
                return Err(Error::Conflict);
            }
            Ok(next)
        });
        let next = match result {
            Ok(next) => next,
            Err(error) => {
                self.invalidate();
                return Err(error);
            }
        };
        self.snapshot = Some(next);
        self.cells.clear();
        Ok(())
    }
    /// None means unhydrated/stale; caller takes a safe miss path, never a hop.
    /// required_revision is the caller's latest committed receipt watermark.
    pub fn occupancy(&mut self, at: Point, required_revision: u64) -> Option<Occupancy> {
        let snapshot = self.snapshot.as_ref()?;
        if snapshot.revision() != required_revision {
            return None;
        }
        if let Some(hit) = self.cells.get(&at) {
            return Some(hit.clone());
        }
        let value = snapshot.world().occupancy(at);
        if self.cells.len() == 64 {
            self.cells.pop_first();
        }
        self.cells.insert(at, value.clone());
        Some(value)
    }
    /// Call on disconnect, revocation or a failed snapshot refresh.
    pub fn invalidate(&mut self) {
        self.snapshot = None;
        self.cells.clear();
    }
}
