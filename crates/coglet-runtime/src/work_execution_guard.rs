//! Native-only calibrated Work fences. These checks return no transferable
//! permit: invoke again under the actual entry, commit, effect or writer owner.
//! The current receiver has one lifetime admission/projection. Once opted in,
//! its whole guest transaction is conservatively Work-dependent (including file
//! writes and logs). Do not infer that guest-authored correlation labels make a
//! transaction independent. Runtimes which never admit calibrated Work retain
//! their previous behavior. This is not a multi-request scheduler or Authority.
use super::*;
use coglet_types::work_clock::CLOCK_PATH;

fn denied() -> String {
    "permission_denied: calibrated Work execution fenced".into()
}

impl RuntimeService {
    #[cfg(feature = "device")]
    pub(crate) fn check_calibrated_work_dispatch(
        &self,
        session: &crate::SurfaceSession,
        id: &str,
        encoded: &str,
    ) -> Result<()> {
        self.check_work_execution_live()?;
        if self.surface_epoch(session.surface()) != session.grant_epoch() {
            return Err(denied());
        }
        let saved = self
            .state
            .dispatches
            .get(id)
            .ok_or("Work dispatch missing")?;
        self.check_work_execution_action(&saved.intent)?;
        if saved.stopped
            || saved.terminal_at.is_some()
            || saved.accept.is_some()
            || saved.surface != session.surface()
            || encoded != saved.envelope_hex
        {
            return Err(denied());
        }
        session.authorize(
            saved.intent["coglet"]
                .as_str()
                .ok_or("missing Work owner")?,
            saved.operation(),
            "action",
            self.watched_clock_observation()?.logical_us(),
        )?;
        Ok(())
    }

    pub(crate) fn calibrated_work_publication_required(&self) -> bool {
        !self.state.work_admissions.is_empty()
            || self.state.runtime.files.files().contains_key(CLOCK_PATH)
            || self
                .state
                .staged_boundary
                .as_ref()
                .is_some_and(|s| s.runtime.files.files().contains_key(CLOCK_PATH))
    }

    /// Fresh check at every native effect/disclosure poll, including each wake
    /// after Pending. Caller independently holds current Store/Authority custody.
    /// No caller timestamp, replay file or tombstone can supply live evidence.
    pub(crate) fn check_work_execution_live(&self) -> Result<()> {
        let projection = |runtime: &Runtime| runtime.files.files().contains_key(CLOCK_PATH);
        if self.state.work_admissions.is_empty() {
            return if projection(&self.state.runtime)
                || self
                    .state
                    .staged_boundary
                    .as_ref()
                    .is_some_and(|s| projection(&s.runtime))
            {
                Err(denied())
            } else {
                Ok(())
            };
        }
        if self.state.work_admissions.len() != 1 || !self.store.is_healthy() {
            return Err(denied());
        }
        #[cfg(not(feature = "device"))]
        return Err(denied());
        #[cfg(feature = "device")]
        {
            let (id, admission) = self
                .state
                .work_admissions
                .iter()
                .next()
                .ok_or_else(denied)?;
            self.check_calibrated_work(id)?;
            // Pending admission owns the staged projection; after commit it owns
            // the retained runtime projection. Compare the entire mapping, not
            // just its deadline or a requester-supplied work epoch.
            let runtime = self
                .state
                .staged_boundary
                .as_ref()
                .map_or(&self.state.runtime, |s| &s.runtime);
            let encoded = runtime.files.files().get(CLOCK_PATH).ok_or_else(denied)?;
            if encoded.len() > 8192 {
                return Err(denied());
            }
            let mapping: coglet_types::work_clock::ClockMapping =
                serde_json::from_slice(&crate::filesystem::decode_hex(encoded)?)
                    .map_err(|_| denied())?;
            if mapping != admission.execution.mapping {
                return Err(denied());
            }
            Ok(())
        }
    }

    /// Call immediately before native guest entry, including detached entry
    /// AFTER reacquiring the actual coordinator. Re-run before committing the
    /// returned transaction: entry permission cannot authorize a late return.
    pub(crate) fn check_work_execution_inputs(
        &self,
        events: &[Value],
        inputs: &Value,
    ) -> Result<()> {
        self.check_work_execution_live()?;
        if self.state.work_admissions.is_empty() {
            return Ok(());
        }
        for event in events {
            self.check_work_execution_event(event)?;
        }
        let mut runtime = self.state.runtime.clone();
        if let Some(changes) = inputs["boundary"].as_array() {
            runtime.apply_boundary_changes(changes)?;
        }
        for message in
            crate::boundary::inbox_with_profile(&runtime.files, self.state.contract_profile)?
        {
            self.check_work_execution_event(&message["event"])?;
        }
        Ok(())
    }

    /// Shared event/async-response/timer fence. Missing evidence refuses BEFORE
    /// inbox materialization or a timer wake can become guest-visible.
    pub(crate) fn check_work_execution_event(&self, event: &Value) -> Result<()> {
        self.check_work_execution_live()?;
        if self.state.work_admissions.is_empty() || event["kind"] != "intent.assign" {
            return Ok(());
        }
        let admission = event["payload"]["request"]
            .as_str()
            .and_then(|id| self.state.work_admissions.get(id))
            .ok_or_else(denied)?;
        if event != &admission.event {
            return Err(denied());
        }
        Ok(())
    }

    /// Final action handoff/publication check. The original deadline in args
    /// remains in the origin domain; only the outer action uses the fixed local
    /// deadline. Neither is rewritten to make a late result look current.
    pub(crate) fn check_work_execution_action(&self, action: &Value) -> Result<()> {
        self.check_work_execution_live()?;
        if self.state.work_admissions.is_empty() || action["capability"] != "intent.complete" {
            return Ok(());
        }
        let admission = action["args"]["request"]
            .as_str()
            .and_then(|id| self.state.work_admissions.get(id))
            .ok_or_else(denied)?;
        check_completion(admission, action)
    }

    /// Provider request handoff/final-write guard; repeat this at the actual
    /// provider poll, not only when placing a request in a queue.
    pub(crate) fn check_work_execution_llm(&self, request: &Value) -> Result<()> {
        self.check_work_execution_live()?;
        if !self.state.work_admissions.is_empty()
            && !self
                .state
                .work_admissions
                .values()
                .any(|a| request["correlation_id"] == a.event["correlation_id"])
        {
            return Err(denied());
        }
        Ok(())
    }

    /// Recheck the whole transaction immediately before durable publication.
    /// Files/logs are covered even when the guest staged no ABI host effects.
    pub(crate) fn check_work_execution_commit(&self, result: &Value) -> Result<()> {
        self.check_work_execution_live()?;
        for action in result["journal"]["actions"]
            .as_array()
            .into_iter()
            .flatten()
        {
            self.check_work_execution_action(action)?;
        }
        for request in result["journal"]["llm_requests"]
            .as_array()
            .into_iter()
            .flatten()
        {
            self.check_work_execution_llm(request)?;
        }
        Ok(())
    }
}

impl StepHost {
    /// Native wrapper calls this after guest return, before accepting staged
    /// files/effects. Pure offline replay must not call native permission gates.
    pub(crate) fn check_work_execution(&self, service: &RuntimeService) -> Result<()> {
        service.check_work_execution_live()?;
        for action in &self.actions {
            service.check_work_execution_action(action)?;
        }
        for request in &self.llm_requests {
            service.check_work_execution_llm(request)?;
        }
        Ok(())
    }
}

fn check_completion(admission: &WorkAdmission, action: &Value) -> Result<()> {
    if action["coglet"] != admission.event["payload"]["executor"]
        || action["correlation_id"] != admission.event["correlation_id"]
        || action["deadline"] != admission.execution.local_deadline
        || [
            "request", "owner", "executor", "turn", "call", "epoch", "deadline",
        ]
        .iter()
        .any(|key| action["args"][*key] != admission.event["payload"][*key])
    {
        return Err(denied());
    }
    Ok(())
}

#[cfg(test)]
#[path = "work_execution_guard_tests.rs"]
mod tests;
