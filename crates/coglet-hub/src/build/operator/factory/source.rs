//! Trusted-local original-ticket admission and source-only worker dispatch.
//! Protected configuration is authority; request JSON and worker output are not.
//! No promotion, approval, native command execution or recoverable gate authority.
use super::*;
use coglet_worker_control::{AdapterError, AuroraWorker, SignedSourceJob, WorkerJob, WorkerStatus};
use rusqlite::{OptionalExtension, params};
use serde_json::json;
use std::{
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

#[path = "source_candidate.rs"]
mod candidate;
pub use candidate::FactorySourceRecipe;

/// Provision out of band after original ticket/disclosure review, never decode
/// this from a model, remote ticket, worker result or ordinary router request.
/// This initial profile admits EXACT approved source jobs, not arbitrary goals.
/// Gates/manage ceilings stay with the protected completion/Operator pins.
pub struct FactorySourcePin {
    pub uid: u32,
    /// Exact provisioned CP origin/lane/source-profile destination identity.
    pub worker_destination: String,
    pub job: WorkerJob,
    pub deployment: FactoryDeployment,
    pub logical_expires_at: u64,
    /// A dedicated immutable source snapshot, not a repository selected by input.
    pub source_root: PathBuf,
    /// SHA256 of JSON BTreeMap<relative path, lowercase hex bytes>. This separately
    /// approves every disclosed byte, including read-only source outside edits.
    pub disclosure_sha256: String,
}

/// One protected original request. An append-only Store reservation binds the
/// complete pin, issuer, original clock mapping and signed source before I/O.
/// A failed/expired/unknown run never releases or renews its finite reservation.
pub struct FactorySourceDispatcher {
    pin: FactorySourcePin,
    key: SigningKey,
    epoch: Arc<AuthorityEpoch>,
    generation: u64,
    binding: String,
}

impl FactorySourceDispatcher {
    pub fn provision(
        store: &mut Store,
        pin: FactorySourcePin,
        key: SigningKey,
        epoch: Arc<AuthorityEpoch>,
    ) -> Result<Self> {
        if !epoch.same_store(store)
            || pin.logical_expires_at == 0
            || pin.logical_expires_at > i64::MAX as u64
            || !pin.source_root.is_absolute()
            || pin.deployment.source.is_empty()
            || pin.deployment.code.is_empty()
        {
            return Err(Error::Denied);
        }
        super::super::super::checked("hub-hash", &json!(pin.disclosure_sha256))?;
        let generation = epoch.current()?;
        // An owner-controlled issuer/public-key rotation is a different pin, not
        // permission to forget an earlier consumed ticket or source disclosure.
        let binding = hash(&serde_json::to_vec(&json!({
            "uid":pin.uid, "worker_destination":pin.worker_destination,
            "job":pin.job.value(), "manifest":pin.deployment.manifest,
            "code":pin.deployment.code, "source":pin.deployment.source,
            "logical_expires_at":pin.logical_expires_at, "source_root":pin.source_root,
            "disclosure":pin.disclosure_sha256,"issuer":hex::encode(key.verifying_key().as_bytes()),
            "epoch":epoch.id,"generation":generation
        }))?);
        store.db.execute_batch("CREATE TABLE IF NOT EXISTS factory_source_fences_v1(
            owner TEXT NOT NULL,ticket TEXT NOT NULL,pending INTEGER NOT NULL,PRIMARY KEY(owner,ticket));
            CREATE TRIGGER IF NOT EXISTS factory_source_fences_no_replace BEFORE INSERT ON factory_source_fences_v1
            WHEN EXISTS(SELECT 1 FROM factory_source_fences_v1 WHERE owner=NEW.owner AND ticket=NEW.ticket)
            BEGIN SELECT RAISE(ABORT,'retained Factory source fence'); END;
            CREATE TRIGGER IF NOT EXISTS factory_source_fences_no_delete BEFORE DELETE ON factory_source_fences_v1
            BEGIN SELECT RAISE(ABORT,'retained Factory source fence'); END;
            CREATE TABLE IF NOT EXISTS factory_source_admissions_v1(
            owner TEXT NOT NULL,ticket TEXT NOT NULL,binding TEXT NOT NULL,
            record TEXT NOT NULL,PRIMARY KEY(owner,ticket));
            CREATE TRIGGER IF NOT EXISTS factory_source_admissions_no_update BEFORE UPDATE ON factory_source_admissions_v1
            BEGIN SELECT RAISE(ABORT,'retained Factory source admission'); END;
            CREATE TRIGGER IF NOT EXISTS factory_source_admissions_no_delete BEFORE DELETE ON factory_source_admissions_v1
            BEGIN SELECT RAISE(ABORT,'retained Factory source admission'); END;
            CREATE TRIGGER IF NOT EXISTS factory_source_admissions_no_replace BEFORE INSERT ON factory_source_admissions_v1
            WHEN EXISTS(SELECT 1 FROM factory_source_admissions_v1 WHERE owner=NEW.owner AND ticket=NEW.ticket)
            BEGIN SELECT RAISE(ABORT,'retained Factory source admission'); END;")?;
        candidate::install(store)?;
        Ok(Self {
            pin,
            key,
            epoch,
            generation,
            binding,
        })
    }

    fn authenticate<E: coglet_engine::Engine>(
        &self,
        store: &Store,
        peer: &tokio::net::UnixStream,
        request: &Value,
        guest: &LocalFactoryGuest<'_, E>,
    ) -> Result<()> {
        if !self.epoch.same_store(store)
            || self.epoch.current()? != self.generation
            || peer.peer_cred().map_err(|_| Error::Denied)?.uid() != self.pin.uid
            || request != self.pin.job.value()
            || guest.deployment.source != self.pin.deployment.source
            || guest.deployment.manifest != self.pin.deployment.manifest
            || guest.deployment.code != self.pin.deployment.code
        {
            return Err(Error::Denied);
        }
        let now = guest
            .runtime
            .verify_database_application(
                guest.db,
                &self.pin.deployment.manifest,
                &self.pin.deployment.code,
            )
            .map_err(|_| Error::Denied)?;
        guest
            .db
            .check_factory_ticket_source(&self.pin.deployment.source)
            .map_err(|_| Error::Denied)?;
        guest.db.dispatch_fence().map_err(|_| Error::Denied)?;
        if now >= self.pin.logical_expires_at {
            return Err(Error::Denied);
        }
        Ok(())
    }

    /// Native authenticated entry. Runs the actual Factory guest before ANY
    /// remote request; lost replies/reopen reuse the original admission and guest
    /// receipts. Call on the serialized blocking runtime/DB owner. The supplied
    /// worker must have the matching installed protected source profile, not a
    /// generic coding-agent profile. This method never enables that deployment.
    pub fn run<E: coglet_engine::Engine>(
        &self,
        store: &mut Store,
        peer: &tokio::net::UnixStream,
        request: &Value,
        guest: &mut LocalFactoryGuest<'_, E>,
        worker: &AuroraWorker,
    ) -> Result<WorkerStatus> {
        if worker.destination_identity() != self.pin.worker_destination {
            return Err(Error::Denied);
        }
        self.authenticate(store, peer, request, guest)?;
        let record = self.admission(store)?;
        self.current(&record)?;
        let job = SignedSourceJob::verify(
            self.pin.job.clone(),
            record["envelope"].clone(),
            &self.key.verifying_key().to_bytes(),
        )
        .map_err(adapter)?;
        let ticket = self.pin.job.value()["ticket"]
            .as_str()
            .ok_or(Error::Invalid)?;
        let original = json!({"target":request["target"],"base":request["base"],
            "goal":request["goal"],"expires_at":self.pin.logical_expires_at});
        let queued = guest.command(ticket, &json!({"op":"submit","request":original}))?;
        self.check_record(&queued, &original)?;
        // Stable mutation identity reconciles a crash between admission, guest
        // commit, remote create and returned candidate. Never manufacture done.
        if !matches!(queued["state"].as_str(), Some("queued" | "building")) {
            return Err(Error::Denied);
        }
        let building = guest.command(ticket, &json!({"op":"building"}))?;
        self.check_record(&building, &original)?;
        if building["state"] != "building" {
            return Err(Error::Denied);
        }
        let latest: Value = serde_json::from_str(
            &guest
                .db
                .factory_ticket_current(&self.pin.deployment.source, ticket)
                .map_err(|_| Error::Denied)?,
        )?;
        self.check_record(&latest, &original)?;
        if latest["state"] != "building" {
            return Err(Error::Denied);
        }
        self.authenticate(store, peer, request, guest)?;
        // Final pre-I/O and post-reply checks share the retained boot/epoch/cut.
        // Additional existing worker guards are composed, not discarded.
        let epoch = self.epoch.clone();
        let generation = self.generation;
        let owner = self.pin.deployment.source.clone();
        let original_ticket = ticket.to_owned();
        let record_for_guard = record.clone();
        let cut = request["deadline_unix_ms"].as_u64().ok_or(Error::Invalid)?;
        let transport_epoch = epoch.clone();
        let transport_record = record.clone();
        let transport_owner = owner.clone();
        let transport_ticket = original_ticket.clone();
        let guarded = worker
            .with_admission_guard(Arc::new(move || {
                observe(
                    &record_for_guard,
                    &epoch,
                    generation,
                    &owner,
                    &original_ticket,
                    cut,
                )
                .map_err(|_| AdapterError::Conflict("source authority unavailable".into()))?;
                Ok(())
            }))
            .with_exchange_fence(Arc::new(move || {
                exchange_fence(
                    &transport_record,
                    &transport_epoch,
                    generation,
                    &transport_owner,
                    &transport_ticket,
                    cut,
                )
                .map(|db| Box::new(db) as Box<dyn Send>)
                .map_err(|_| AdapterError::Conflict("source authority unavailable".into()))
            }));
        let clock = || self.current(&record).unwrap_or(u64::MAX);
        guarded.submit_source(&job, clock).map_err(adapter)?;
        let status = guarded.poll_source(&job, clock).map_err(adapter)?;
        self.authenticate(store, peer, request, guest)?;
        self.current(&record)?;
        if let WorkerStatus::Candidate(candidate) = &status {
            self.retain_candidate(store, &record, candidate)?;
        }
        Ok(status)
    }

    fn check_record(&self, record: &Value, original: &Value) -> Result<()> {
        if record["owner"] != self.pin.deployment.source
            || record["request"] != *original
            || !record["failure"].is_null()
            || !record["completion"].is_null()
        {
            return Err(Error::Denied);
        }
        Ok(())
    }
    fn current(&self, record: &Value) -> Result<u64> {
        if self.epoch.current()? != self.generation {
            return Err(Error::Denied);
        }
        let now = observe(
            record,
            &self.epoch,
            self.generation,
            &self.pin.deployment.source,
            self.pin.job.value()["ticket"]
                .as_str()
                .ok_or(Error::Invalid)?,
            self.pin.job.value()["deadline_unix_ms"]
                .as_u64()
                .ok_or(Error::Invalid)?,
        )?;
        let job = self.pin.job.value();
        if now < job["admitted_unix_ms"].as_u64().ok_or(Error::Invalid)?
            || now >= job["deadline_unix_ms"].as_u64().ok_or(Error::Invalid)?
        {
            return Err(Error::Denied);
        }
        Ok(now)
    }
    fn admission(&self, store: &mut Store) -> Result<Value> {
        let ticket = self.pin.job.value()["ticket"]
            .as_str()
            .ok_or(Error::Invalid)?;
        // Read first: a source snapshot may have been retired after admission.
        // Recovery uses retained bytes, never captures a newer tree or re-signs.
        if let Some(record) = self.retained(store, ticket)? {
            return Ok(record);
        }
        // The first clock sample is an observation too. Clear this pending
        // marker only in the same commit as the original clock/admission.
        let mut record =
            initial_observation(&store.db, &self.pin.deployment.source, ticket, || {
                let (boot, micros) =
                    coglet_runtime::supervisor_clock_sample().map_err(|_| Error::Denied)?;
                Ok(json!({"boot":boot,"continuous_ms":micros/1000,"unix_ms":wall_ms()?}))
            })?;
        let unix_ms = record["unix_ms"].as_u64().ok_or(Error::Denied)?;
        let cut = self.pin.job.value()["deadline_unix_ms"]
            .as_u64()
            .ok_or(Error::Invalid)?;
        if mapped_now(&record)? >= cut
            || unix_ms
                < self.pin.job.value()["admitted_unix_ms"]
                    .as_u64()
                    .ok_or(Error::Invalid)?
        {
            return Err(Error::Denied);
        }
        let source = super::super::super::source::read(&self.pin.source_root)?;
        let source: BTreeMap<String, String> = source
            .into_iter()
            .map(|(p, b)| (p, hex::encode(b)))
            .collect();
        if hash(&serde_json::to_vec(&source)?) != self.pin.disclosure_sha256 {
            return Err(Error::Denied);
        }
        let files: BTreeMap<String, String> = source
            .into_iter()
            .map(|(p, b)| (format!("/code/{p}"), b))
            .collect();
        let grant = json!({"version":1,"job":self.pin.job.value(),"source_files":files});
        let bytes = SignedSourceJob::signing_message(&grant).map_err(adapter)?;
        let envelope =
            json!({"grant":grant,"signature":hex::encode(self.key.sign(&bytes).to_bytes())});
        SignedSourceJob::verify(
            self.pin.job.clone(),
            envelope.clone(),
            &self.key.verifying_key().to_bytes(),
        )
        .map_err(adapter)?;
        record["envelope"] = envelope;
        record["outstanding_microunits"] = self.pin.job.value()["spend_microunits"].clone();
        record["settled_microunits"] = json!(0);
        // Capture/signing precede this writer. Any failure retains uncertainty.
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let saved: Option<(String,String)> = tx.query_row(
            "SELECT binding,record FROM factory_source_admissions_v1 WHERE owner=?1 AND ticket=?2",
            params![self.pin.deployment.source,ticket], |r| Ok((r.get(0)?,r.get(1)?))).optional()?;
        if let Some((binding, saved)) = saved {
            if binding != self.binding {
                return Err(Error::Denied);
            }
            return Ok(serde_json::from_str(&saved)?);
        }
        let generation: String = tx.query_row(
            "SELECT generation FROM main.optimizer_authority_epochs_v1 WHERE id=?1",
            [&self.epoch.id],
            |r| r.get(0),
        )?;
        if generation != self.generation.to_string() || mapped_now(&record)? >= cut {
            return Err(Error::Denied);
        }
        tx.execute(
            "INSERT INTO factory_source_admissions_v1 VALUES(?1,?2,?3,?4)",
            params![
                self.pin.deployment.source,
                ticket,
                self.binding,
                serde_json::to_string(&record)?
            ],
        )?;
        crate::audit(
            &tx,
            json!({"method":"local.factory.source.admit","ticket":ticket,
            "binding":self.binding,"request_sha256":self.pin.job.digest()}),
        )?;
        if tx.execute("UPDATE main.factory_source_fences_v1 SET pending=0 WHERE owner=?1 AND ticket=?2 AND pending=1",
            params![self.pin.deployment.source, ticket])? != 1 {
            return Err(Error::Denied);
        }
        tx.commit()?;
        Ok(record)
    }
    fn retained(&self, store: &Store, ticket: &str) -> Result<Option<Value>> {
        let saved: Option<(String,String)> = store.db.query_row(
            "SELECT binding,record FROM factory_source_admissions_v1 WHERE owner=?1 AND ticket=?2",
            params![self.pin.deployment.source,ticket], |r| Ok((r.get(0)?,r.get(1)?))).optional()?;
        saved
            .map(|(binding, saved)| {
                if binding != self.binding || saved.len() > 450_000 {
                    return Err(Error::Denied);
                }
                Ok(serde_json::from_str(&saved)?)
            })
            .transpose()
    }
}
#[cfg(test)]
#[path = "source_clock_tests.rs"]
mod tests;

fn adapter(error: AdapterError) -> Error {
    match error {
        AdapterError::Uncertain => Error::Unavailable,
        _ => Error::Denied,
    }
}
fn wall_ms() -> Result<u64> {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Denied)?
            .as_millis(),
    )
    .map_err(|_| Error::Denied)
}
fn observe(
    record: &Value,
    epoch: &AuthorityEpoch,
    generation: u64,
    owner: &str,
    ticket: &str,
    cut: u64,
) -> Result<u64> {
    let db = rusqlite::Connection::open_with_flags(
        &epoch.path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )?;
    begin_observation(&db, owner, ticket)?;
    // Observe even if independent authority was revoked in the meantime.
    match mapped_now(record) {
        Ok(now) if now < cut && epoch.current()? == generation => {
            if db.execute("UPDATE main.factory_source_fences_v1 SET pending=0 WHERE owner=?1 AND ticket=?2 AND pending=1",params![owner,ticket])? != 1 {
                return Err(Error::Denied);
            }
            Ok(now)
        }
        _ => Err(Error::Denied),
    }
}
fn begin_observation(db: &rusqlite::Connection, owner: &str, ticket: &str) -> Result<()> {
    // Persist a pending observation BEFORE sampling. A crash or failed later
    // write leaves it latched; expiry never depends on a successful error write.
    let tx = rusqlite::Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    let pending: Option<bool> = tx
        .query_row(
            "SELECT pending FROM main.factory_source_fences_v1 WHERE owner=?1 AND ticket=?2",
            params![owner, ticket],
            |r| r.get(0),
        )
        .optional()?;
    match pending {
        Some(true) => return Err(Error::Denied),
        Some(false) => {
            tx.execute(
                "UPDATE main.factory_source_fences_v1 SET pending=1 WHERE owner=?1 AND ticket=?2",
                params![owner, ticket],
            )?;
        }
        None => {
            tx.execute(
                "INSERT INTO main.factory_source_fences_v1 VALUES(?1,?2,1)",
                params![owner, ticket],
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}
fn initial_observation(
    db: &rusqlite::Connection,
    owner: &str,
    ticket: &str,
    sample: impl FnOnce() -> Result<Value>,
) -> Result<Value> {
    begin_observation(db, owner, ticket)?;
    sample()
}
// The same SQLite writer used by Kernel's revoke_in transaction fences final
// authorization and transport entry, even across independently reopened handles.
// Keep this separate connection alive through the bounded exchange; drop rolls
// back the read-only transaction before post-exchange observations run.
fn exchange_fence(
    record: &Value,
    epoch: &AuthorityEpoch,
    generation: u64,
    owner: &str,
    ticket: &str,
    cut: u64,
) -> Result<rusqlite::Connection> {
    let db = rusqlite::Connection::open_with_flags(
        &epoch.path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )?;
    db.execute_batch("BEGIN IMMEDIATE")?;
    let current: String = db.query_row(
        "SELECT generation FROM main.optimizer_authority_epochs_v1 WHERE id=?1",
        [&epoch.id],
        |r| r.get(0),
    )?;
    if current != generation.to_string() {
        return Err(Error::Denied);
    }
    let pending: bool = db.query_row(
        "SELECT pending FROM main.factory_source_fences_v1 WHERE owner=?1 AND ticket=?2",
        params![owner, ticket],
        |r| r.get(0),
    )?;
    if pending {
        return Err(Error::Denied);
    }
    if !matches!(mapped_now(record), Ok(now) if now < cut) {
        db.execute(
            "UPDATE main.factory_source_fences_v1 SET pending=1 WHERE owner=?1 AND ticket=?2",
            params![owner, ticket],
        )?;
        db.execute_batch("COMMIT")?;
        return Err(Error::Denied);
    }
    Ok(db)
}
fn mapped_now(record: &Value) -> Result<u64> {
    let (boot, micros) = coglet_runtime::supervisor_clock_sample().map_err(|_| Error::Denied)?;
    if record["boot"] != boot {
        return Err(Error::Denied);
    }
    let before = record["continuous_ms"].as_u64().ok_or(Error::Denied)?;
    let elapsed = (micros / 1000).checked_sub(before).ok_or(Error::Denied)?;
    let mapped = record["unix_ms"]
        .as_u64()
        .ok_or(Error::Denied)?
        .checked_add(elapsed)
        .ok_or(Error::Denied)?;
    // Neither backwards wall adjustment nor reopen extends the original cut.
    Ok(mapped.max(wall_ms()?))
}
