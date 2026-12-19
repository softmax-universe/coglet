//! Protected application snapshots and database/WAL continuity.
use super::*;

impl RuntimeService {
    /// Protected local application check, not an authority import. Verify the
    /// CURRENT complete code map/manifest and reconciled DB/WAL before consuming
    /// application completion. The returned time is the original logical clock.
    pub fn verify_database_application(
        &self,
        db: &Database,
        manifest: &Value,
        code: &BTreeMap<String, String>,
    ) -> Result<u64> {
        self.require_deliverable()?;
        self.verify_database(db).map_err(|e| e.to_string())?;
        db.dispatch_fence()?;
        self.require_uncontained_browser_export()?;
        let actual: BTreeMap<_, _> = self
            .state
            .runtime
            .files
            .files()
            .iter()
            .filter(|(p, _)| p.starts_with("/code/"))
            .map(|(p, b)| (p.clone(), b.clone()))
            .collect();
        if manifest != &self.state.runtime.manifest || code != &actual || code.is_empty() {
            return Err("application code/manifest mismatch".into());
        }
        Ok(self.state.runtime.time)
    }

    /// Protected embedding snapshot for bounded immutable-inbox admission. This
    /// does not authenticate a remote caller or expose contained/private history.
    pub fn database_application_inbox(
        &self,
        db: &Database,
        manifest: &Value,
        code: &BTreeMap<String, String>,
    ) -> Result<(Value, u64, Option<String>)> {
        let now = self.verify_database_application(db, manifest, code)?;
        let inbox = self
            .state
            .runtime
            .files
            .files()
            .get("/data/inbox.jsonl")
            .cloned();
        if inbox.as_ref().is_some_and(|s| s.len() > 2_097_152) {
            return Err("local inbox bound exceeded".into());
        }
        Ok((
            self.state.runtime.trace_id.clone().ok_or("missing trace")?,
            now,
            inbox,
        ))
    }

    /// Open only an existing operator-provisioned DB, then verify WAL continuity.
    /// Initial DB creation/migration remains a separate trusted caller operation.
    pub fn open_database(
        &self,
        root: &std::path::Path,
    ) -> std::result::Result<Database, coglet_db::ContinuityError> {
        let owner = self.state.runtime.manifest["id"]
            .as_str()
            .ok_or(coglet_db::ContinuityError::Mismatch)?;
        let db = Database::open_existing(root, owner)
            .map_err(|_| coglet_db::ContinuityError::Unavailable)?;
        self.verify_database(&db)?;
        Ok(db)
    }

    /// Existing markers atomically bind each successful DB decision to its WAL
    /// record. Legacy pairs use the same witness; no absent marker is rebound.
    pub fn verify_database(
        &self,
        db: &Database,
    ) -> std::result::Result<(), coglet_db::ContinuityError> {
        use coglet_db::ContinuityError;
        if self.state.runtime.manifest["id"].as_str() != Some(db.owner()) {
            return Err(ContinuityError::Mismatch);
        }
        // The store retains prior segments too; active runtime records alone
        // would lose the origin witness after an archive cut.
        for (index, record) in self.store.record_heads().iter().enumerate() {
            if record["status"] == "committed" && record.get("db_after").is_some() {
                db.verify_committed(
                    self.store
                        .database_record_bytes(index)
                        .ok_or(ContinuityError::Mismatch)?,
                    database_profile(self.state.contract_profile),
                )?;
            }
        }
        Ok(())
    }
}
