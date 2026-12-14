//! Execute outside coordinator/authority locks, retaining the SAME WAL fence.
//! The original worker's returned journal is reconciled into current host state,
//! never a stale preguest clone that could erase concurrent inbox admission.
use super::*;
use crate::phase_evidence::{Phase, Sink, mark};
use std::sync::{Arc, Mutex};

type EntryGate<'a> = dyn Fn(&dyn Fn() -> Result<()>) -> Result<()> + 'a;
#[cfg(test)]
#[path = "../detached_replay_tests.rs"]
mod tests;
type LiveGate<'a> = dyn Fn(&mut RuntimeService, &Value) -> Result<()> + 'a;
type ExecuteAtEntry<E> =
    fn(&mut E, &Value, &mut StepHost, &dyn Fn() -> Result<()>) -> Result<EngineReport>;

struct DetachedBasis {
    files_hash: String,
    manifest: Value,
    staged: Vec<Value>,
    #[cfg(feature = "private-ownership-foundation")]
    private_context: Value,
}

struct SharedAttempt<'a, E> {
    phase: &'a Option<Sink>,
    service: &'a Arc<Mutex<RuntimeService>>,
    engine: &'a mut E,
    authorized: &'a EntryGate<'a>,
    live: &'a LiveGate<'a>,
    basis: &'a DetachedBasis,
    authority: &'a crate::entry_authority::EntryAuthority,
    execute_at_entry: Option<ExecuteAtEntry<E>>,
    #[cfg(unix)]
    native_mcp: &'a [Arc<crate::native_mcp::NativeMcpAuthority>],
}
impl<E: Engine> Engine for SharedAttempt<'_, E> {
    fn metadata(&self) -> Option<Value> {
        self.engine.metadata()
    }
    fn admit(&mut self, inputs: &Value, host: &StepHost) -> Result<()> {
        self.engine.admit(inputs, host)
    }
    fn execute(&mut self, inputs: &Value, host: &mut StepHost) -> Result<EngineReport> {
        // Authority providers acquire SQL first and invoke this WAL callback
        // under that guard. Neither guard survives into actual guest execution.
        let fence = || {
            mark(self.phase, Phase::FenceEnter);
            let result = self.authority.with(|recheck| {
                (self.authorized)(&|| {
                    let mut service = self
                        .service
                        .lock()
                        .map_err(|_| "runtime service poisoned")?;
                    service.require_detached_entry(inputs, self.basis)?;
                    (self.live)(&mut service, inputs)?;
                    self.authority.check_target(&service)?;
                    recheck()?;
                    let mut next = service.state.clone();
                    // begin_attempt's speculative ServiceState is not the live detached
                    // coordinator. Retain classification in the SAME actual entry WAL
                    // frame; native reconciliation must not lose the private producer
                    // custody or manufacture it after the guest has already returned.
                    #[cfg(feature = "private-ownership-foundation")]
                    service.private_step_note(
                        &mut next,
                        inputs["events"].as_array().ok_or("missing events")?,
                        &self.basis.private_context,
                    );
                    // Same durable begin boundary as the non-detached attempt: the
                    // fence frame retains the attempt counter before guest entry.
                    if let Some(managed) = &mut next.managed {
                        managed.policy_begin()?;
                    }
                    next.runtime.unresolved_attempt = Some(inputs.clone());
                    next.work_attempt_origin = if inputs["grants"]
                        .as_array()
                        .is_some_and(|g| g.iter().any(|g| g == "intent.request"))
                    {
                        service.work_origin()?
                    } else {
                        None
                    };
                    next.fenced_staged_prefix =
                        Some(next.staged_boundary.as_ref().map_or(0, |s| s.changes.len()));
                    recheck()?;
                    self.authority.check_target(&service)?;
                    service.store.commit(
                        &serde_json::to_value(&next).map_err(|e| e.to_string())?,
                        None,
                    )?;
                    let prior = std::mem::replace(&mut service.state, next);
                    #[cfg(unix)]
                    let native_refused = self
                        .native_mcp
                        .iter()
                        .any(|approval| approval.check_live().is_err());
                    #[cfg(not(unix))]
                    let native_refused = false;
                    if native_refused
                        || service
                            .native_stopping
                            .load(std::sync::atomic::Ordering::Acquire)
                        || recheck().is_err()
                        || self.authority.check_target(&service).is_err()
                    {
                        // The fence write may have blocked past the app cutoff. We
                        // still have exclusive custody and know the guest never ran.
                        // If this write fails, retain the unknown-attempt fence.
                        service.store.commit(
                            &serde_json::to_value(&prior).map_err(|e| e.to_string())?,
                            None,
                        )?;
                        service.state = prior;
                        return Err("permission_denied".into());
                    }
                    drop(prior);
                    Ok(())
                })
            });
            crate::phase_evidence::returned(self.phase, Phase::FenceReturn, result)?;
            mark(self.phase, Phase::EngineEnter);
            Ok(())
        };
        let mut result = if let Some(execute) = self.execute_at_entry {
            execute(self.engine, inputs, host, &fence)
        } else {
            fence()?;
            self.engine.execute(inputs, host)
        };
        if let Ok(report) = &mut result
            && let Ok(service) = self.service.lock()
        {
            crate::execution::log_capacity_gate(&service.store, host, report);
        }
        mark(self.phase, Phase::EngineReturn);
        result
    }
    fn database_observation(&mut self, committed: bool) -> Result<Option<DatabaseObservation>> {
        self.engine.database_observation(committed)
    }
}

pub(crate) struct DetachedRun {
    phase: Option<Sink>,
    inputs: Value,
    runtime: Runtime,
    basis: DetachedBasis,
    #[cfg(unix)]
    pub(super) native_mcp: Vec<Arc<crate::native_mcp::NativeMcpAuthority>>,
}
impl RuntimeService {
    fn require_detached_entry(&self, inputs: &Value, basis: &DetachedBasis) -> Result<()> {
        if self
            .native_stopping
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err("permission_denied".into());
        }
        if !self.detached_execution {
            return Err("missing detached execution custody".into());
        }
        self.require_deliverable_inner()?;
        Self::check_work_inputs(
            &self.state,
            inputs["events"].as_array().ok_or("missing events")?,
            inputs,
        )?;
        if inputs["coglet"] != self.state.runtime.manifest["id"]
            || inputs["step"] != self.state.runtime.step
            || inputs["previous"] != self.state.runtime.previous
            || basis.files_hash != self.state.runtime.files.tree_hash()?
            || basis.manifest != self.state.runtime.manifest
            || basis.staged
                != self
                    .state
                    .staged_boundary
                    .as_ref()
                    .map(|s| s.changes.clone())
                    .unwrap_or_default()
            || self
                .state
                .router
                .batch(inputs["events"].as_array().ok_or("missing events")?.len())?
                != *inputs["events"].as_array().unwrap()
        {
            return Err("detached attempt reservation changed".into());
        }
        Ok(())
    }
    #[cfg(any(test, feature = "device"))]
    pub(super) fn prepare_detached(&mut self, context: &Value) -> Result<Option<DetachedRun>> {
        self.prepare_detached_batch(context, false)
    }

    pub(super) fn prepare_detached_batch(
        &mut self,
        context: &Value,
        single_wake: bool,
    ) -> Result<Option<DetachedRun>> {
        if self.entry_authority.is_some() {
            return Err("current entry authority required".into());
        }
        self.prepare_detached_batch_current(context, single_wake, &|| Ok(()))
    }

    pub(super) fn prepare_detached_batch_current(
        &mut self,
        context: &Value,
        single_wake: bool,
        recheck: &dyn Fn() -> Result<()>,
    ) -> Result<Option<DetachedRun>> {
        let phase = self.store.phase_sink();
        mark(&phase, Phase::PrepareEnter);
        let result = (|| {
            self.require_deliverable()?;
            let Some((inputs, _, next)) =
                self.begin_attempt_batch_current(context, single_wake, recheck)?
            else {
                return Ok(None);
            };
            let basis = DetachedBasis {
                files_hash: self.state.runtime.files.tree_hash()?,
                manifest: self.state.runtime.manifest.clone(),
                #[cfg(feature = "private-ownership-foundation")]
                private_context: context.clone(),
                staged: self
                    .state
                    .staged_boundary
                    .as_ref()
                    .map(|s| s.changes.clone())
                    .unwrap_or_default(),
            };
            self.detached_execution = true;
            Ok(Some(DetachedRun {
                phase: phase.clone(),
                basis,
                inputs,
                runtime: next.runtime,
                #[cfg(unix)]
                native_mcp: Vec::new(),
            }))
        })();
        crate::phase_evidence::returned(&phase, Phase::PrepareReturn, result)
    }
    pub(crate) fn execute_detached(
        service: &Arc<Mutex<Self>>,
        run: DetachedRun,
        engine: &mut impl Engine,
        authorized: &EntryGate<'_>,
        live: &LiveGate<'_>,
    ) -> Result<()> {
        Self::execute_detached_with_entry(service, run, engine, authorized, live, None)
    }

    pub(super) fn execute_detached_with_entry<E: Engine>(
        service: &Arc<Mutex<Self>>,
        mut run: DetachedRun,
        engine: &mut E,
        authorized: &EntryGate<'_>,
        live: &LiveGate<'_>,
        execute_at_entry: Option<ExecuteAtEntry<E>>,
    ) -> Result<()> {
        let authority = crate::entry_authority::EntryAuthority::capture(service)?;
        let mut attempt = SharedAttempt {
            phase: &run.phase,
            service,
            engine,
            authorized,
            live,
            basis: &run.basis,
            authority: &authority,
            execute_at_entry,
            #[cfg(unix)]
            native_mcp: &run.native_mcp,
        };
        mark(&run.phase, Phase::StepEnter);
        let result = run.runtime.step(&run.inputs, &mut attempt);
        mark(&run.phase, Phase::StepReturn);
        // A failed admission has no fence; an unknown entered outcome retains
        // its durable fence even after dropping the in-process reservation.
        match result {
            Ok(result) => {
                // The original worker's own ordered appends: explicit custody,
                // validated against the derived output by the recovery commit.
                let logs = std::mem::take(&mut run.runtime.step_logs);
                let record = &result["journal"];
                if authority.is_work() {
                    authority.with(|recheck| {
                        let mut locked = service.lock().map_err(|_| "runtime service poisoned")?;
                        authority.check_target(&locked)?;
                        (live)(&mut locked, &run.inputs)?;
                        recheck()?;
                        locked.recover_detached_attempt_current(record, &logs, recheck)?;
                        locked.observe_durable_guest_result(record);
                        Ok(())
                    })
                } else {
                    // Ordinary non-Work reconciliation retains original audit
                    // semantics even when a Surface grant expired in the guest.
                    Self::recover_detached_shared(service, record, &logs)
                }
            }
            Err(error) => Err(error),
        }
    }
}
