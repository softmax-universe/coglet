//! [`SnapshotSkillsView`]: a read-only skills view for local hosts.
//!
//! Queries run directly on a point-in-time snapshot through [`SkillsEngine`], so they cost no coglet
//! step and never grow `/data/inbox.jsonl`. Each query also returns its [`QueryTelemetryDelta`]; the
//! host batches those and flushes them asynchronously with `SkillsIn::RecordQueryBatch`.
//!
//! Snapshot sources expose the coglet's `/data/<rel>` overlay and, optionally, an immutable packaged
//! base at `/code/skills-base/<rel>`. A value (including a tombstone) in `/data` always wins; only a
//! true miss falls through to the base, exactly like [`coglet_skills::OverlayStore`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use coglet_skills::{
    EngineError, QueryTelemetryDelta, ReadOnlySkillStore, ReadReply, ResolvedDeps, SearchHit,
    SearchRequest, SkillsEngine, SkillsIn, StoreError, Summary,
};

use crate::guard::{check_rel, read_opt, resolve};

/// Where the overlay's skill state lives inside a coglet snapshot.
const DATA_PREFIX: &str = "/data/";
/// Optional immutable base layer (packaged skills) shipped in the coglet's code mount.
const BASE_PREFIX: &str = "/code/skills-base/";

enum Source {
    /// ABI snapshot: absolute path -> lowercase hex (decoded lazily, one file at a time).
    Runtime(BTreeMap<String, String>),
    Fs(coglet_fs::Snapshot),
    Dir(PathBuf),
}

/// Read-only [`ReadOnlySkillStore`] over a runtime snapshot, an fs snapshot or a directory.
pub struct SnapshotSkillsView {
    source: Source,
}

impl SnapshotSkillsView {
    /// View over the public hex-encoded file map of a `coglet_runtime::Snapshot`. Only the files a
    /// query touches are hex-decoded.
    pub fn from_runtime_snapshot(snapshot: &coglet_runtime::Snapshot) -> Self {
        Self {
            source: Source::Runtime(snapshot.files().clone()),
        }
    }

    /// View over a decoded `coglet_fs::Snapshot`.
    pub fn from_fs_snapshot(snapshot: &coglet_fs::Snapshot) -> Self {
        Self {
            source: Source::Fs(snapshot.clone()),
        }
    }

    /// Read-only view over a directory (a CAOS working tree). No write path exists on this type.
    pub fn from_dir(root: &Path) -> Self {
        Self {
            source: Source::Dir(root.to_path_buf()),
        }
    }

    fn read_absolute(&self, path: &str) -> Result<Option<Vec<u8>>, StoreError> {
        match &self.source {
            Source::Runtime(files) => match files.get(path) {
                None => Ok(None),
                Some(encoded) => hex::decode(encoded).map(Some).map_err(|e| {
                    StoreError::Corrupt(format!("snapshot file {path} is not valid hex: {e}"))
                }),
            },
            Source::Fs(snap) => match snap.read(path) {
                Ok(b) => Ok(Some(b.to_vec())),
                Err(coglet_fs::Error::NotFound) => Ok(None),
                Err(e) => Err(StoreError::Backend(format!("snapshot read {path}: {e}"))),
            },
            Source::Dir(_) => Ok(None),
        }
    }

    // ------------------------------------------------------------------ convenience queries

    pub fn summary(&mut self) -> Result<(Summary, QueryTelemetryDelta), EngineError> {
        SkillsEngine::new().summary(self)
    }

    pub fn search(
        &mut self,
        req: &SearchRequest,
    ) -> Result<(Vec<SearchHit>, QueryTelemetryDelta), EngineError> {
        SkillsEngine::new().search(self, req)
    }

    pub fn read(&mut self, path: &str) -> Result<(ReadReply, QueryTelemetryDelta), EngineError> {
        SkillsEngine::new().read(self, path)
    }

    pub fn resolve_deps(
        &mut self,
        path: &str,
    ) -> Result<(ResolvedDeps, QueryTelemetryDelta), EngineError> {
        SkillsEngine::new().resolve_deps(self, path)
    }

    /// Folds buffered query deltas into the single message that flushes them to the coglet.
    pub fn batch(deltas: Vec<QueryTelemetryDelta>) -> SkillsIn {
        SkillsIn::RecordQueryBatch { deltas }
    }
}

impl ReadOnlySkillStore for SnapshotSkillsView {
    fn get_raw(&mut self, rel_path: &str) -> Result<Option<Vec<u8>>, StoreError> {
        check_rel(rel_path)?;
        if let Source::Dir(root) = &self.source {
            return read_opt(&resolve(root, rel_path)?);
        }
        // The overlay (`/data`) wins, tombstones included; only a true miss falls to the base.
        if let Some(bytes) = self.read_absolute(&format!("{DATA_PREFIX}{rel_path}"))? {
            return Ok(Some(bytes));
        }
        self.read_absolute(&format!("{BASE_PREFIX}{rel_path}"))
    }
}
