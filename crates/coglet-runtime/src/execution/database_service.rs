//! Durable ABI 0.2 database path of `RuntimeService` (ADR-0013).
//!
//! One guest attempt flows: intent fence (WAL) -> guest through the shared
//! engine with native DB calls -> the COMPLETE next `ServiceState` (router
//! consumption, boundary, files, effects, dispatch order) is prepared as the
//! decision's `artifacts` -> `Unit::complete` (prepare, marker commit, journal)
//! -> the `WalJournal` collaborator atomically writes that exact state and the
//! exact record bytes into the WAL. Restart/uncertain-commit recovery calls the
//! SAME `WalJournal` through `Database::recover`; it never executes a guest.
//!
//! Lossless storage: the record is the deterministic CBOR byte string produced
//! once at step time. It is stored verbatim in the WAL (`commit_database`) and
//! exported verbatim. JSON appears only as a derived projection for chain
//! checks and is recomputed from the bytes on open. Artifacts are the
//! deterministic CBOR of the JSON `ServiceState`, the same value the WAL stores.
use super::*;
use crate::database::{DatabaseHost, Deployment, admit_with_profile, database_profile};
use crate::journal::database_projection_with_profile;
use coglet_db::{Catalog, Database, Decision, Journal, Recovered, StepId, Unit};
use coglet_engine::{Engine as SharedEngine, Limits, StepInput};
use coglet_types::Value as V;
use std::time::{Duration, Instant};

/// Which journal publication a host-supplied availability gate is guarding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Publication {
    Committed,
    Aborted,
}

/// Optional host seam consulted before every journal publication (live and
/// recovery). Returning an error models an unavailable journal: the decision
/// stays held for recovery; nothing is aborted or lost.
pub type JournalGate<'a> = &'a mut dyn FnMut(Publication, &StepId) -> Result<()>;

/// Everything a database-bearing attempt needs beyond the shared context.
pub struct DatabaseStep<'a, 'g, E: SharedEngine> {
    pub engine: &'a E,
    pub code: &'a [u8],
    pub deployment: Deployment<'a>,
    pub db: &'a mut Database,
    pub catalog: &'a Catalog,
    pub runtime_bytes: u32,
    pub stack_bytes: u32,
    pub gate: Option<JournalGate<'g>>,
}

struct DbAttempt<'a, E: SharedEngine> {
    engine: &'a E,
    code: &'a [u8],
    runtime_bytes: u32,
    stack_bytes: u32,
    deployment: Option<Deployment<'a>>,
    db: Option<&'a mut Database>,
    catalog: &'a Catalog,
    schema_version: u64,
    catalog_hash: String,
    unit: Option<Unit<'a>>,
    prepared: Option<(E::Instance, StepInput, Instant, u32)>,
    db_before: u64,
    calls: Vec<V>,
}

impl<E: SharedEngine> Engine for DbAttempt<'_, E> {
    fn metadata(&self) -> Option<Value> {
        let metadata = self.engine.metadata();
        Some(json!({"build":metadata.build,"policy":metadata.compute_mode}))
    }
    fn admit(&mut self, inputs: &Value, host: &StepHost) -> Result<()> {
        self.unit = None;
        self.prepared = None;
        self.calls.clear();
        let started = Instant::now();
        if host.files.files().get("/code/bin/step.wasm") != Some(&hex::encode(self.code)) {
            return Err("database engine code pin mismatch".into());
        }
        let budgets = &inputs["budgets"];
        validate("budgets", budgets)?;
        let limits = Limits {
            compute_mode: budgets["compute_mode"]
                .as_str()
                .ok_or("compute mode")?
                .into(),
            compute: budgets["compute"].as_u64().ok_or("compute")?,
            memory_pages: u32::try_from(budgets["memory_pages"].as_u64().ok_or("memory pages")?)
                .map_err(|_| "memory pages overflow")?,
            host_bytes: budgets["host_bytes"].as_u64().ok_or("host bytes")?,
            runtime_bytes: self.runtime_bytes,
            stack_bytes: self.stack_bytes,
            deadline: started
                .checked_add(Duration::from_micros(
                    budgets["wall_time_us"].as_u64().ok_or("wall time")?,
                ))
                .ok_or("deadline overflow")?,
        };
        let pages = limits.memory_pages;
        let db = self.db.take().ok_or("database already admitted")?;
        let deployment = self
            .deployment
            .take()
            .ok_or("deployment already admitted")?;
        // Admission failures happen before guest entry and before any intent
        // fence: the batch stays retryable.
        let (unit, instance) = admit_with_profile(
            self.engine,
            self.code,
            deployment,
            db,
            self.catalog,
            limits,
            host.contract_profile,
        )?;
        self.db_before = unit.revision();
        self.unit = Some(unit);
        self.prepared = Some((
            instance,
            StepInput {
                events: cbor(&inputs["events"])?,
                step: inputs["step"].as_u64().ok_or("step")?,
                logical_time: inputs["logical_time"].as_u64().ok_or("logical time")?,
                seed: inputs["seed"].as_u64().ok_or("seed")?,
            },
            started,
            pages,
        ));
        Ok(())
    }
    fn execute(&mut self, _inputs: &Value, host: &mut StepHost) -> Result<EngineReport> {
        let (instance, input, started, pages) = self
            .prepared
            .take()
            .ok_or("database execution requires successful admission")?;
        let mut unit = self.unit.take().ok_or("missing database unit")?;
        let (outcome, calls, poisoned_return) = {
            let mut native = DatabaseHost::new(&mut unit, host);
            let outcome = native.execute(instance, input);
            (outcome, native.calls().to_vec(), native.poisoned_return())
        };
        self.unit = Some(unit);
        self.calls = calls;
        let failure = if poisoned_return {
            Some(json!({"kind":"guest_return","error":{"code":"conflict",
                "message":"database unit poisoned by a failed call","retryable":false}}))
        } else {
            outcome.result.err().map(native_engine::engine_failure)
        };
        Ok(EngineReport {
            usage: json!({"compute":outcome.compute_used,"host_bytes":outcome.host_bytes_used,
                "memory_pages":pages,"wall_time_us":u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX)}),
            failure,
        })
    }
    fn database_observation(&mut self, committed: bool) -> Result<Option<DatabaseObservation>> {
        let used = self
            .calls
            .iter()
            .any(|call| matches!(call, V::Map(m) if m.iter().any(|(k, v)| matches!((k, v), (V::Text(k), V::Text(v)) if k == "op" && v == "db"))));
        if !used {
            // No database call: ordinary ABI 0.1 commit/abort. Dropping the unit
            // rolls back nothing; it never held a transaction.
            self.unit = None;
            return Ok(None);
        }
        let db_after = if committed {
            self.unit
                .as_ref()
                .ok_or("missing database unit")?
                .resulting_revision()?
        } else {
            // Report-level failure (budgets) after a clean guest return.
            self.unit.as_mut().ok_or("missing database unit")?.abort();
            self.db_before
        };
        Ok(Some(DatabaseObservation {
            calls: self.calls.clone(),
            db_before: self.db_before,
            db_after,
            schema_version: self.schema_version,
            catalog_hash: self.catalog_hash.clone(),
        }))
    }
}

/// The single journal collaborator: live `Unit::complete` and
/// `Database::recover` both publish through it, idempotently, into the WAL.
struct WalJournal<'s, 'g> {
    store: &'s mut DurableStore,
    gate: Option<JournalGate<'g>>,
}
impl WalJournal<'_, '_> {
    fn check(&mut self, kind: Publication, id: &StepId) -> Result<()> {
        match &mut self.gate {
            Some(gate) => historical_scope(false, || gate(kind, id)),
            None => Ok(()),
        }
    }
    /// Exact record AND artifact receipt must match. Legacy committed records
    /// without a receipt cannot establish identical artifacts; fail closed.
    fn already(&self, id: &StepId, record: &[u8], artifacts_hash: Option<&str>) -> Result<bool> {
        for (index, existing) in self.store.records().iter().enumerate().rev() {
            if existing.get("step") == Some(&json!(id.step))
                && existing["trace_id"] == id.trace_id
                && existing["coglet"] == id.coglet
            {
                return match self.store.database_record_bytes(index) {
                    Some(bytes)
                        if bytes == record
                            && self.store.database_artifacts_hash(index) == artifacts_hash =>
                    {
                        Ok(true)
                    }
                    _ => Err(format!(
                        "conflicting journal publication for step {}",
                        id.step
                    )),
                };
            }
        }
        Ok(false)
    }
    fn current(&self) -> Result<ServiceState> {
        serde_json::from_value(self.store.state().ok_or("missing WAL state")?.clone())
            .map_err(|e| e.to_string())
    }
}
impl Journal for WalJournal<'_, '_> {
    fn publish_committed(&mut self, id: &StepId, record: &[u8], artifacts: &[u8]) -> Result<()> {
        self.check(Publication::Committed, id)?;
        if self.already(id, record, Some(&digest(artifacts)))? {
            return Ok(());
        }
        let projection =
            database_projection_with_profile(record, self.current()?.contract_profile)?;
        if projection["status"] != "committed" {
            return Err("committed publication carries a non-committed record".into());
        }
        let saved: Value = coglet_types::decode_profile(artifacts)?
            .deserialized()
            .map_err(|e| e.to_string())?;
        // The ordered log stream of the step is serialized INSIDE the exact
        // artifacts (so its custody is the receipted artifact hash and survives
        // a crash between prepare and publish). It is not part of ServiceState.
        let mut saved = saved;
        let delta = match saved.as_object_mut().and_then(|o| o.remove("log_stream")) {
            None => crate::log_stream::Delta::default(),
            Some(Value::String(text)) if !text.is_empty() => {
                crate::log_stream::Delta::from_bytes(text.as_bytes())?
            }
            Some(_) => return Err("invalid prepared log stream".into()),
        };
        // Snapshot's hash mode is deliberately not serialized. Rehydrate it
        // against the validated prepared record's ABI, not an ambient caller's
        // mode: old PREPARED artifacts carry CBOR snapshot hashes, never Git ids.
        let state: ServiceState = historical_scope(legacy_version(&projection["version"]), || {
            serde_json::from_value(saved).map_err(|e| e.to_string())
        })?;
        let runtime = &state.runtime;
        if legacy_version(&runtime.manifest["version"]) != legacy_version(&projection["version"])
            || runtime.unresolved_attempt.is_some()
            || runtime.previous != projection["record_hash"]
            || json!(runtime.step) != json!(projection["step"].as_u64().ok_or("step")? + 1)
            || json!(runtime.time) != projection["logical_time"]
            || json!(runtime.files.tree_hash()?) != projection["output_hash"]
        {
            return Err("prepared state is not the successor of the prepared record".into());
        }
        self.check_fence(&projection)?;
        // Host metadata (router, clock anchor, surface epochs, heard barriers,
        // dispatches, private events, staged boundary) may legitimately have
        // changed after the fence. Derive the successor from the CURRENT WAL
        // state exactly as ABI 0.1 recovery does, then require the prepared
        // runtime and dispatch order to agree with that derivation.
        let mut current = self.current()?;
        // Admission-time step provenance is part of the exact prepared artifacts,
        // not reconstructed by Runtime::reconstruct. Retain ONLY this attempt's
        // contribution before deriving host completion (including its receipt).
        // Never restore the prepared binding/actor/epoch maps: they may have been
        // revoked while publication was held. Legacy missing custody stays absent.
        let completed_step = projection["step"].as_u64().ok_or("step")?;
        if let Some(provenance) = state.private_step_provenance.get(&completed_step) {
            current
                .private_step_provenance
                .insert(completed_step, provenance.clone());
        }
        let mut derived =
            RuntimeService::reconcile_attempt(&current, self.store.records(), &projection)?;
        Self::retain_later_boundary(&current, &mut derived)?;
        let mut prepared = state.runtime.clone();
        prepared.next_source_seq = prepared
            .next_source_seq
            .max(current.runtime.next_source_seq);
        prepared.time = prepared.time.max(current.runtime.time);
        prepared.retained_blobs = current.runtime.retained_blobs.clone();
        let json_of = |v: &Runtime| serde_json::to_value(v).map_err(|e| e.to_string());
        if json_of(&prepared)? != json_of(&derived.runtime)?
            || state.dispatch_order != derived.dispatch_order
        {
            return Err("prepared state differs from state derived from the journal".into());
        }
        let saved = serde_json::to_value(&derived).map_err(|e| e.to_string())?;
        self.store
            .commit_database_artifacts(&saved, record, artifacts, &delta)
    }
    fn publish_abort(&mut self, id: &StepId, record: &[u8]) -> Result<()> {
        self.check(Publication::Aborted, id)?;
        if self.already(id, record, None)? {
            return Ok(());
        }
        let projection =
            database_projection_with_profile(record, self.current()?.contract_profile)?;
        if projection["status"] != "aborted" || projection["failure"]["kind"] != "db_recovery_abort"
        {
            return Err("abort publication carries a non-recovery-abort record".into());
        }
        // The abort carries no artifacts. Its host state is derived exactly as
        // for any durable ABI abort: the fenced attempt input in the WAL plus
        // the recorded observation, with wakes consumed and boundary kept.
        let current = self.current()?;
        let mut next =
            RuntimeService::reconcile_attempt(&current, self.store.records(), &projection)?;
        Self::retain_later_boundary(&current, &mut next)?;
        self.store.commit_database(
            &serde_json::to_value(&next).map_err(|e| e.to_string())?,
            record,
        )
    }
}
impl WalJournal<'_, '_> {
    /// Preserve post-fence boundary appends for either authoritative decision.
    fn retain_later_boundary(current: &ServiceState, derived: &mut ServiceState) -> Result<()> {
        let consumed = current
            .runtime
            .unresolved_attempt
            .as_ref()
            .and_then(|a| a["boundary"].as_array())
            .cloned()
            .unwrap_or_default();
        let used = current
            .fenced_staged_prefix
            .ok_or("missing fenced staged prefix receipt")?;
        if let Some(staged) = &current.staged_boundary {
            if used > staged.changes.len()
                || used > consumed.len()
                || staged.changes[..used] != consumed[..used]
            {
                return Err("fenced staged prefix differs from prepared boundary".into());
            }
            let rest = staged.changes[used..].to_vec();
            if !rest.is_empty() {
                let mut runtime = derived.runtime.clone();
                runtime.apply_boundary_changes(&rest)?;
                runtime.next_source_seq = derived.runtime.next_source_seq;
                derived.staged_boundary = Some(StagedBoundary {
                    changes: rest,
                    runtime,
                });
            }
        } else if used != 0 {
            return Err("fenced staged prefix missing from current state".into());
        }
        Ok(())
    }
    /// The WAL must hold the entry fence of exactly this attempt.
    fn check_fence(&self, projection: &Value) -> Result<()> {
        let current = self.current()?;
        let inputs = current
            .runtime
            .unresolved_attempt
            .as_ref()
            .ok_or("no fenced attempt for this publication")?;
        for key in [
            "trace_id",
            "coglet",
            "step",
            "previous",
            "logical_time",
            "seed",
            "engine",
            "budgets",
            "grants",
            "events",
            "boundary",
        ] {
            if projection.get(key) != inputs.get(key) {
                return Err(format!("publication differs from fenced attempt: {key}"));
            }
        }
        Ok(())
    }
}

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
        for (index, record) in self.store.records().iter().enumerate() {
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

    /// Run the next batch through a real or mock shared engine with the ABI 0.2
    /// database import. Mirrors `run_next`: Ok(None) when nothing is queued. Any
    /// error after guest entry leaves the attempt fenced; call
    /// `recover_database` (never rerun the guest).
    pub fn run_next_database<E: SharedEngine>(
        &mut self,
        context: &Value,
        step: DatabaseStep<'_, '_, E>,
    ) -> Result<Option<Value>> {
        self.run_next_database_authorized(context, step, None)
    }

    pub(crate) fn run_next_database_authorized<E: SharedEngine>(
        &mut self,
        context: &Value,
        step: DatabaseStep<'_, '_, E>,
        authorized: Option<&dyn Fn() -> Result<()>>,
    ) -> Result<Option<Value>> {
        if guest_read::selected(&self.state.runtime.manifest) {
            return Err("combined database and guest read profiles are unsupported".into());
        }
        let DatabaseStep {
            engine,
            code,
            deployment,
            db,
            catalog,
            runtime_bytes,
            stack_bytes,
            gate,
        } = step;
        self.require_deliverable()?;
        self.verify_database(db).map_err(|e| e.to_string())?;
        // Previous decisions must be reconciled before a new step (held).
        db.reconciled()?;
        // Authenticated deployment pins must be exactly what the durable
        // runtime and this attempt's recorded grants are (before any fence).
        if deployment.manifest != &self.state.runtime.manifest {
            return Err("deployment manifest differs from the runtime manifest".into());
        }
        let mut granted: Vec<&str> = context["grants"]
            .as_array()
            .ok_or("missing context grants")?
            .iter()
            .map(|g| g.as_str().ok_or("invalid context grant"))
            .collect::<std::result::Result<_, _>>()?;
        let mut pinned: Vec<&str> = deployment.grants.iter().map(String::as_str).collect();
        granted.sort_unstable();
        pinned.sort_unstable();
        if granted != pinned {
            return Err("deployment grants differ from the context grants".into());
        }
        // A separately bound entry provider cannot be bypassed by this composition.
        if self.entry_authority.is_some() {
            return Err("current entry authority required".into());
        }
        let check = || authorized.map_or(Ok(()), |check| check());
        check()?;
        let Some((inputs, events, mut next)) =
            self.begin_attempt_batch_current(context, false, &check)?
        else {
            return Ok(None);
        };
        let mut adapter = DbAttempt {
            engine,
            code,
            runtime_bytes,
            stack_bytes,
            schema_version: deployment.pins.schema_version,
            catalog_hash: deployment.pins.catalog_hash.clone(),
            deployment: Some(deployment),
            db: Some(db),
            catalog,
            unit: None,
            prepared: None,
            db_before: 0,
            calls: Vec::new(),
        };
        let mut attempt = DurableAttempt {
            engine: &mut adapter,
            store: &mut self.store,
            before: &self.state,
            work_origin: next.work_attempt_origin.clone(),
            entered: None,
            authorized,
        };
        let result = next.runtime.step(&inputs, &mut attempt);
        let entered = attempt.entered;
        if let Some(inputs) = entered {
            if let Some(saved) = self.store.state() {
                self.state = serde_json::from_value(saved.clone()).map_err(|e| e.to_string())?;
            }
            self.state.runtime.unresolved_attempt = Some(inputs);
            self.state.fenced_staged_prefix = Some(
                self.state
                    .staged_boundary
                    .as_ref()
                    .map_or(0, |s| s.changes.len()),
            );
        }
        let result = result?;
        Self::consume_attempt(&mut next, &events, &result, &self.state.runtime.files)?;
        let logs = Self::take_step_logs(&mut next.runtime)?;
        let state = serde_json::to_value(&next).map_err(|e| e.to_string())?;
        let Some(raw) = result["record_raw"].as_str() else {
            // No database call happened: ordinary ABI commit of a 0.1 record.
            drop(adapter);
            check()?;
            self.store
                .commit_with_logs(&state, Some(&result["journal"]), &logs)?;
            self.state = next;
            return Ok(Some(result));
        };
        let raw = hex::decode(raw).map_err(|e| e.to_string())?;
        if result["journal"]["status"] == "aborted" {
            // The unit was rolled back inside the adapter; an aborted attempt has
            // no marker and nothing to prepare. Persist it with the same exact
            // bytes through the WAL. An abort exposes no log entries.
            drop(adapter);
            check()?;
            self.store.commit_database(&state, &raw)?;
            self.state = next;
            return Ok(Some(result));
        }
        let unit = adapter.unit.take().ok_or("missing database unit")?;
        let mut prepared = state;
        if !logs.is_empty() {
            prepared["log_stream"] =
                Value::String(String::from_utf8(logs.bytes).map_err(|e| e.to_string())?);
        }
        let decision = Decision {
            record: raw,
            artifacts: cbor(&prepared)?,
        };
        let mut journal = WalJournal {
            store: &mut self.store,
            gate,
        };
        unit.complete(&decision, &mut journal)?;
        self.state = next;
        Ok(Some(result))
    }

    /// Authoritative recovery of an uncertain/crashed database decision, with
    /// NO guest execution: marker present rolls the exact prepared decision
    /// forward; marker absent publishes the host-decided `db_recovery_abort`;
    /// a DB or journal error is `held:` and keeps the preparation and the fence.
    /// The in-memory state is then reloaded from the WAL through the same full
    /// validation as `open`, whatever the outcome.
    pub fn recover_database(
        &mut self,
        db: &mut Database,
        gate: Option<JournalGate<'_>>,
    ) -> Result<Recovered> {
        self.verify_database(db).map_err(|e| e.to_string())?;
        Self::validate_gateway_origin(
            &self.state,
            self.store.records(),
            self.gateway_origin.as_ref(),
        )?;
        let result = {
            let mut journal = WalJournal {
                store: &mut self.store,
                gate,
            };
            historical_scope(
                legacy_version(&self.state.runtime.manifest["version"]),
                || {
                    db.recover_with_profile(
                        &mut journal,
                        database_profile(self.state.contract_profile),
                    )
                },
            )
        };
        if self.store.is_healthy() {
            let saved = self.store.state().ok_or("missing WAL state")?.clone();
            let restored = Self::restore(
                &self.store,
                &self.configured,
                &saved,
                &self.catalog,
                &self.state.supervisor_reads,
            )?;
            Self::validate_gateway_origin(
                &restored,
                self.store.records(),
                self.gateway_origin.as_ref(),
            )?;
            self.state = restored;
        }
        if result.is_ok() {
            self.upgrade_hash_if_ready()?;
        }
        result
    }

    /// Whether an entered attempt is still fenced (needs `recover_database`).
    pub fn has_unresolved_attempt(&self) -> bool {
        self.state.runtime.unresolved_attempt.is_some()
    }

    /// Exact ABI journal bytes (u32be framing; ABI 0.2 records verbatim).
    pub fn export_journal(&self, output: impl std::io::Write) -> Result<()> {
        self.require_uncontained_browser_export()?;
        if guest_read::selected(&self.state.runtime.manifest) {
            return Err("guest read journal is private".into());
        }
        self.store.export_journal(output)
    }
}

#[cfg(test)]
mod tests;
