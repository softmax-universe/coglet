//! Path-addressed skill storage: a read-only primitive, a mutable primitive, and adapters.
//!
//! A store maps relative paths (`skills/<cat>/<name>.json`) to canonical JSON bytes. Deletion that
//! must shadow a lower layer is a tombstone *value*, never an absence: `OverlayStore::remove` writes
//! [`TOMBSTONE_BYTES`] into the upper layer so the base can never show through again.

use std::collections::BTreeMap;

use coglet_actors::StepContext;

/// Value stored in an overlay's upper layer to mask a path of the base layer.
pub const TOMBSTONE_BYTES: &[u8] = br#"{"tombstone":true}"#;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreError {
    /// Backing store refused the operation.
    Backend(String),
    /// Stored bytes failed validation (corrupt state).
    Corrupt(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Backend(m) => write!(f, "store backend error: {m}"),
            Self::Corrupt(m) => write!(f, "corrupt store state: {m}"),
        }
    }
}

impl std::error::Error for StoreError {}

pub trait ReadOnlySkillStore {
    /// Raw bytes at `rel_path`, including tombstone markers.
    fn get_raw(&mut self, rel_path: &str) -> Result<Option<Vec<u8>>, StoreError>;

    /// Live bytes at `rel_path`; a tombstone reads as absent.
    fn get(&mut self, rel_path: &str) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self
            .get_raw(rel_path)?
            .filter(|bytes| bytes.as_slice() != TOMBSTONE_BYTES))
    }
}

pub trait SkillStore: ReadOnlySkillStore {
    fn put(&mut self, rel_path: &str, bytes: &[u8]) -> Result<(), StoreError>;
    fn remove(&mut self, rel_path: &str) -> Result<(), StoreError>;
}

impl<T: ReadOnlySkillStore + ?Sized> ReadOnlySkillStore for &mut T {
    fn get_raw(&mut self, rel_path: &str) -> Result<Option<Vec<u8>>, StoreError> {
        (**self).get_raw(rel_path)
    }
}

impl<T: SkillStore + ?Sized> SkillStore for &mut T {
    fn put(&mut self, rel_path: &str, bytes: &[u8]) -> Result<(), StoreError> {
        (**self).put(rel_path, bytes)
    }
    fn remove(&mut self, rel_path: &str) -> Result<(), StoreError> {
        (**self).remove(rel_path)
    }
}

/// Deterministic in-memory store for tests and pure replays.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemStore {
    pub files: BTreeMap<String, Vec<u8>>,
}

impl MemStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl ReadOnlySkillStore for MemStore {
    fn get_raw(&mut self, rel_path: &str) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self.files.get(rel_path).cloned())
    }
}

impl SkillStore for MemStore {
    fn put(&mut self, rel_path: &str, bytes: &[u8]) -> Result<(), StoreError> {
        self.files.insert(rel_path.to_owned(), bytes.to_vec());
        Ok(())
    }
    fn remove(&mut self, rel_path: &str) -> Result<(), StoreError> {
        self.files.remove(rel_path);
        Ok(())
    }
}

/// Adapter over the transactional `/data` of a `ManagedCell` step.
pub struct StepContextStore<'a> {
    ctx: &'a mut StepContext,
}

impl<'a> StepContextStore<'a> {
    pub fn new(ctx: &'a mut StepContext) -> Self {
        Self { ctx }
    }
}

impl ReadOnlySkillStore for StepContextStore<'_> {
    fn get_raw(&mut self, rel_path: &str) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self.ctx.read_data(rel_path).map(<[u8]>::to_vec))
    }
}

impl SkillStore for StepContextStore<'_> {
    fn put(&mut self, rel_path: &str, bytes: &[u8]) -> Result<(), StoreError> {
        self.ctx.write_data(rel_path, bytes.to_vec());
        Ok(())
    }
    fn remove(&mut self, rel_path: &str) -> Result<(), StoreError> {
        self.ctx.remove_data(rel_path);
        Ok(())
    }
}

/// Copy-on-write layering: reads prefer `upper` (including its tombstones), writes go to `upper`.
pub struct OverlayStore<Base, Upper> {
    pub base: Base,
    pub upper: Upper,
}

impl<Base, Upper> OverlayStore<Base, Upper> {
    pub fn new(base: Base, upper: Upper) -> Self {
        Self { base, upper }
    }
}

impl<Base: ReadOnlySkillStore, Upper: ReadOnlySkillStore> ReadOnlySkillStore
    for OverlayStore<Base, Upper>
{
    fn get_raw(&mut self, rel_path: &str) -> Result<Option<Vec<u8>>, StoreError> {
        // Both live payloads and tombstones in `upper` win; only a true miss falls through.
        match self.upper.get_raw(rel_path)? {
            Some(bytes) => Ok(Some(bytes)),
            None => self.base.get_raw(rel_path),
        }
    }
}

impl<Base: ReadOnlySkillStore, Upper: SkillStore> SkillStore for OverlayStore<Base, Upper> {
    fn put(&mut self, rel_path: &str, bytes: &[u8]) -> Result<(), StoreError> {
        self.upper.put(rel_path, bytes)
    }
    fn remove(&mut self, rel_path: &str) -> Result<(), StoreError> {
        // Never `upper.remove()`: that would unmask the base layer.
        self.upper.put(rel_path, TOMBSTONE_BYTES)
    }
}
