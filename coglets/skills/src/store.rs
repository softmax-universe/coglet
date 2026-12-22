use coglet_guest_rust::{Context, Host, HostError};
use coglet_skills::{ReadOnlySkillStore, SkillStore, StoreError, TOMBSTONE_BYTES};

pub const DATA_PREFIX: &str = "/data/";
/// Optional packaged skills, shipped read-only with the code.
pub const BASE_PREFIX: &str = "/code/skills-base/";

/// The skills tree of one step: `/data` layered over [`BASE_PREFIX`], with the semantics of
/// `coglet_skills::OverlayStore` (one type, because both layers share the step's `Context`).
pub struct WasiFsStore<'a, 'h, H: Host> {
    ctx: &'a mut Context<'h, H>,
}

impl<'a, 'h, H: Host> WasiFsStore<'a, 'h, H> {
    pub fn new(ctx: &'a mut Context<'h, H>) -> Self {
        Self { ctx }
    }
}

fn backend(path: &str, error: HostError) -> StoreError {
    StoreError::Backend(format!("{path}: {error:?}"))
}

/// Some paths embed caller-chosen names (`packs/<pack_id>.json`): keep them inside the tree.
fn check_rel(rel_path: &str) -> Result<(), StoreError> {
    if rel_path
        .split('/')
        .any(|s| s.is_empty() || s == "." || s == "..")
    {
        return Err(StoreError::Backend(format!("unsafe path `{rel_path}`")));
    }
    Ok(())
}

impl<H: Host> ReadOnlySkillStore for WasiFsStore<'_, '_, H> {
    fn get_raw(&mut self, rel_path: &str) -> Result<Option<Vec<u8>>, StoreError> {
        check_rel(rel_path)?;
        for prefix in [DATA_PREFIX, BASE_PREFIX] {
            let path = format!("{prefix}{rel_path}");
            if let Some(bytes) = self.ctx.read_file(&path).map_err(|e| backend(&path, e))? {
                return Ok(Some(bytes));
            }
        }
        Ok(None)
    }
}

impl<H: Host> SkillStore for WasiFsStore<'_, '_, H> {
    fn put(&mut self, rel_path: &str, bytes: &[u8]) -> Result<(), StoreError> {
        check_rel(rel_path)?;
        // `coglet-fs` directories are implicit, and the runtime refuses `create_dir`.
        let path = format!("{DATA_PREFIX}{rel_path}");
        self.ctx
            .write_file(&path, bytes)
            .map_err(|e| backend(&path, e))
    }

    /// The guest cannot unlink; a tombstone reads as absent and also masks the base layer.
    fn remove(&mut self, rel_path: &str) -> Result<(), StoreError> {
        self.put(rel_path, TOMBSTONE_BYTES)
    }
}
