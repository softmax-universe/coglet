//! Retained source patch -> key-free pinned Builder; no promotion authority.
use super::*;
use crate::build::{BuildRequest, Builder, Candidate};
use coglet_worker_control::WorkerCandidate;

/// Protected recipe provisioned independently of returned worker bytes. In
/// particular, never derive source/output/manifest pins from the candidate.
pub struct FactorySourceRecipe<'a> {
    pub worker: &'a AuroraWorker,
    pub builder: &'a Builder,
    pub request: &'a BuildRequest,
}

pub(super) fn install(store: &Store) -> Result<()> {
    store.db.execute_batch("CREATE TABLE IF NOT EXISTS factory_source_candidates_v1(
        owner TEXT NOT NULL,ticket TEXT NOT NULL,binding TEXT NOT NULL,
        candidate TEXT NOT NULL,PRIMARY KEY(owner,ticket));
        CREATE TRIGGER IF NOT EXISTS factory_source_candidates_no_update BEFORE UPDATE ON factory_source_candidates_v1
        BEGIN SELECT RAISE(ABORT,'retained Factory candidate'); END;
        CREATE TRIGGER IF NOT EXISTS factory_source_candidates_no_delete BEFORE DELETE ON factory_source_candidates_v1
        BEGIN SELECT RAISE(ABORT,'retained Factory candidate'); END;
        CREATE TRIGGER IF NOT EXISTS factory_source_candidates_no_replace BEFORE INSERT ON factory_source_candidates_v1
        WHEN EXISTS(SELECT 1 FROM factory_source_candidates_v1 WHERE owner=NEW.owner AND ticket=NEW.ticket)
        BEGIN SELECT RAISE(ABORT,'retained Factory candidate'); END;")?;
    Ok(())
}
impl FactorySourceDispatcher {
    /// Runs the original authenticated dispatch/poll path and compiles only its
    /// candidate against the retained disclosure, never a fresh source checkout.
    /// Pending returns None; failed/expired/conflicting work refuses. Compilation
    /// grants no trial/done/promotion, signing, approval or manage authority.
    pub fn build<E: coglet_engine::Engine>(
        &self,
        store: &mut Store,
        peer: &tokio::net::UnixStream,
        request: &Value,
        guest: &mut LocalFactoryGuest<'_, E>,
        recipe: FactorySourceRecipe<'_>,
    ) -> Result<Option<Candidate>> {
        if recipe.builder.target.coglet != self.pin.job.value()["target"] {
            return Err(Error::Denied);
        }
        let candidate = match self.run(store, peer, request, guest, recipe.worker)? {
            WorkerStatus::Pending => return Ok(None),
            WorkerStatus::Candidate(candidate) => candidate,
            WorkerStatus::Failed | WorkerStatus::Expired => return Err(Error::Denied),
        };
        let record = self.admission(store)?;
        self.current(&record)?;
        let signed = SignedSourceJob::verify(
            self.pin.job.clone(),
            record["envelope"].clone(),
            &self.key.verifying_key().to_bytes(),
        )
        .map_err(adapter)?;
        // Verify the original envelope again rather than trust stored JSON as a
        // new disclosure authority. The pin has already authenticated its job.
        let _ = signed;
        let files = record["envelope"]["grant"]["source_files"]
            .as_object()
            .ok_or(Error::Denied)?;
        let mut source = BTreeMap::new();
        for (path, bytes) in files {
            let relative = path.strip_prefix("/code/").ok_or(Error::Denied)?;
            source.insert(
                relative.to_owned(),
                hex::decode(bytes.as_str().ok_or(Error::Denied)?).map_err(|_| Error::Denied)?,
            );
        }
        for (path, bytes) in candidate.files {
            let relative = path.strip_prefix("/code/").ok_or(Error::Denied)?;
            if let Some(bytes) = bytes {
                source.insert(relative.to_owned(), bytes);
            } else if source.remove(relative).is_none() {
                return Err(Error::Denied);
            }
        }
        let built = recipe.builder.compile_source(recipe.request, source)?;
        self.authenticate(store, peer, request, guest)?;
        self.current(&record)?;
        Ok(Some(built))
    }

    pub(super) fn retain_candidate(
        &self,
        store: &mut Store,
        record: &Value,
        candidate: &WorkerCandidate,
    ) -> Result<()> {
        let files: BTreeMap<_, _> = candidate
            .files
            .iter()
            .map(|(p, b)| (p, b.as_ref().map(hex::encode)))
            .collect();
        let raw = serde_json::to_string(&json!({"run_id":candidate.run_id,"files":files}))?;
        let ticket = self.pin.job.value()["ticket"]
            .as_str()
            .ok_or(Error::Invalid)?;
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let generation: String = tx.query_row(
            "SELECT generation FROM main.optimizer_authority_epochs_v1 WHERE id=?1",
            [&self.epoch.id],
            |r| r.get(0),
        )?;
        let pending: bool = tx.query_row(
            "SELECT pending FROM main.factory_source_fences_v1 WHERE owner=?1 AND ticket=?2",
            params![self.pin.deployment.source, ticket],
            |r| r.get(0),
        )?;
        if generation != self.generation.to_string()
            || pending
            || mapped_now(record)?
                >= self.pin.job.value()["deadline_unix_ms"]
                    .as_u64()
                    .ok_or(Error::Invalid)?
        {
            return Err(Error::Denied);
        }
        let saved: Option<(String,String)> = tx.query_row(
            "SELECT binding,candidate FROM main.factory_source_candidates_v1 WHERE owner=?1 AND ticket=?2",
            params![self.pin.deployment.source,ticket], |r| Ok((r.get(0)?,r.get(1)?))).optional()?;
        if let Some((binding, saved)) = saved {
            if binding != self.binding || saved != raw {
                return Err(Error::Denied);
            }
        } else {
            tx.execute(
                "INSERT INTO main.factory_source_candidates_v1 VALUES(?1,?2,?3,?4)",
                params![self.pin.deployment.source, ticket, self.binding, raw],
            )?;
            crate::audit(
                &tx,
                json!({"method":"local.factory.source.candidate","ticket":ticket,
                "binding":self.binding,"candidate_sha256":hash(raw.as_bytes())}),
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}
