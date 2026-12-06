//! Existing transactional decision markers are the WAL/DB continuity witness.
use super::*;

/// A continuity refusal never authorizes creation, repair, or rebinding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContinuityError {
    Unavailable,
    Mismatch,
}
impl std::fmt::Display for ContinuityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "database continuity: {self:?}")
    }
}
impl std::error::Error for ContinuityError {}

impl Database {
    /// Verify a previously published WAL decision without changing either store.
    /// Published=false is legal after journal publication but before cleanup.
    /// This proves retained decisions, not dispatcher-only rollback freedom.
    pub fn verify_committed(
        &self,
        record: &[u8],
        profile: ContractProfile,
    ) -> std::result::Result<(), ContinuityError> {
        let r = coordinator::validate_stored_committed_with_profile(record, profile)
            .map_err(|_| ContinuityError::Mismatch)?;
        let id = StepId {
            coglet: r.coglet.clone(),
            trace_id: r.trace_id,
            step: r.step,
        };
        let marker = self.marker(&id).map_err(|_| ContinuityError::Unavailable)?;
        let revision = self.counters().map_err(|_| ContinuityError::Unavailable)?.0;
        if r.coglet != self.owner
            || revision < r.db_after
            || !marker.is_some_and(|(hash, catalog, revision, _)| {
                hash == r.record_hash && catalog == r.db_catalog_hash && revision == r.db_after
            })
        {
            return Err(ContinuityError::Mismatch);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_only_open_never_creates_or_initializes() {
        let root = tempfile::tempdir().unwrap();
        let owner = "existing-owner";
        assert!(Database::open_existing(root.path(), owner).is_err());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
        let db = Database::open(root.path(), owner).unwrap();
        let path = db.path().to_owned();
        drop(db);
        fs::remove_file(&path).unwrap();
        assert!(Database::open_existing(root.path(), owner).is_err());
        assert!(!path.exists());
        let raw = Connection::open(&path).unwrap();
        raw.execute_batch("CREATE TABLE application(id INTEGER PRIMARY KEY)")
            .unwrap();
        drop(raw);
        let db = Database::open_existing(root.path(), owner).unwrap();
        assert!(db.counters().is_err(), "must not initialize metadata");
        let tables: i64 = db
            .connection
            .query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name LIKE '_coglet_%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tables, 0);
    }
}
