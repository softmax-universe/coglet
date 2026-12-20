//! Projection from retained authenticated dispatch only, no guest evidence input.
use super::*;
use crate::browser_work::{
    BrowserJoinedEvidence, BrowserOperationEvidence, BrowserPolicyOutcome, BrowserRegistration,
};
impl RuntimeService {
    /// Local joined evidence only. Final release must also obtain fresh current
    /// readiness while holding the original WorkRouter writer/publication fence.
    pub fn browser_joined_evidence(
        &self,
        registration: &BrowserRegistration,
        request_id: &str,
        now: u64,
    ) -> Result<BrowserJoinedEvidence> {
        let work = self
            .state
            .browser_custody
            .work
            .get(request_id)
            .ok_or("unavailable: browser work custody missing")?;
        if work.registration != registration.pin()
            || !self.state.browser_custody.contained
            || now < work.admitted_at
        {
            return Err("permission_denied: browser work fenced".into());
        }
        let open_id = work
            .open
            .as_ref()
            .ok_or("unavailable: browser open missing")?;
        let keep_id = work
            .keep
            .as_ref()
            .ok_or("unavailable: browser keep missing")?;
        if open_id == keep_id {
            return Err("permission_denied: browser operation reuse".into());
        }
        let open = self.browser_operation_evidence(registration, open_id)?;
        let keep = self.browser_operation_evidence(registration, keep_id)?;
        let opened = &self.state.dispatches[open_id];
        let kept = &self.state.dispatches[keep_id];
        if !open.permits_success()
            || !keep.permits_success()
            || open.operation() != "browser.open"
            || keep.operation() != "browser.keep"
            || open.correlation_id() != work.correlation
            || keep.correlation_id() != work.correlation
            || open.grant_epoch() != work.browser_epoch
            || keep.grant_epoch() != work.browser_epoch
            || open.tab_id().is_none()
            || open.tab_id() != keep.tab_id()
            || kept.prepared_at
                < opened
                    .terminal_at
                    .ok_or("unavailable: browser open unknown")?
            || opened
                .browser_work
                .as_ref()
                .is_none_or(|w| w.request_digest != work.request_digest)
            || kept
                .browser_work
                .as_ref()
                .is_none_or(|w| w.request_digest != work.request_digest)
            || !kept
                .browser_success_result()?
                .as_object()
                .is_some_and(|v| v.is_empty())
        {
            return Err("permission_denied: browser joined operation evidence mismatch".into());
        }
        let mut tuple = work.request.clone();
        for key in ["kind", "app", "text"] {
            tuple
                .as_object_mut()
                .ok_or("invalid original tuple")?
                .remove(key);
        }
        Ok(BrowserJoinedEvidence {
            request: work.request.clone(),
            tuple,
            request_digest: work.request_digest.clone(),
            correlation_id: work.correlation.clone(),
            binding: work.registration.binding.clone(),
            revision: work.registration.revision.clone(),
            code_generation: work.registration.code_generation,
            delegation_generation: work.registration.delegation_generation,
            open,
            keep,
        })
    }

    /// Local audit evidence only. Current grants/delegation and exact work joins
    /// are separate checks; this method deliberately confers no success authority.
    pub fn browser_operation_evidence(
        &self,
        registration: &BrowserRegistration,
        action_id: &str,
    ) -> Result<BrowserOperationEvidence> {
        // Audit projections use the ORIGINAL admission pin, even after a fence.
        // They are not leases and cannot authorize a new effect or publication.
        let b = registration.binding();
        let d = self
            .state
            .dispatches
            .get(action_id)
            .ok_or("unavailable: no retained browser dispatch")?;
        d.validate(action_id, &self.state.runtime, &self.catalog)?;
        let work = d
            .browser_work
            .as_ref()
            .ok_or("unavailable: no admission-time browser join")?;
        if work.registration != registration.pin()
            || work.request_digest != digest(&cbor(&work.request)?)
            || d.intent["correlation_id"] != work.correlation
            || d.intent["deadline"] != work.request["deadline"]
            || d.prepared_at < work.admitted_at
        {
            return Err("permission_denied: original browser admission mismatch".into());
        }
        if !matches!(d.operation(), "browser.open" | "browser.keep")
            || d.surface != b.browser_adapter
            || d.intent["coglet"] != b.browser_executor
            || self.catalog.operation_pin(d.operation()) != Some(b.browser_catalog_sha256.as_str())
        {
            return Err("permission_denied: browser dispatch binding mismatch".into());
        }
        let terminal_at = d
            .terminal_at
            .ok_or("unavailable: browser outcome unknown")?;
        let accept = d
            .accept
            .as_ref()
            .ok_or("unavailable: browser admission unknown")?;
        let accepted = accept["accepted"]
            .as_bool()
            .ok_or("invalid browser admission")?;
        let outcome = d.outcome.as_ref();
        if accepted && outcome.is_none() {
            return Err("unavailable: browser outcome unknown".into());
        }
        let envelope: Value = crate::profile_codec::decode(
            self.state.runtime.contract_profile.rule("surface-message"),
            &hex::decode(&d.envelope_hex).map_err(|_| "invalid retained envelope")?,
        )?
        .deserialized()
        .map_err(|_| "invalid retained envelope")?;
        let epoch = envelope["body"]["grant_epoch"]
            .as_u64()
            .filter(|v| *v > 0)
            .ok_or("invalid retained browser epoch")?;
        let result = outcome.map(|v| &v["result"]);
        let tab_id = if d.operation() == "browser.keep" {
            d.intent["args"]["tab_id"].as_u64()
        } else {
            result.and_then(|v| v["tab_id"].as_u64())
        };
        Ok(BrowserOperationEvidence {
            action_id: action_id.to_owned(),
            correlation_id: d.intent["correlation_id"]
                .as_str()
                .ok_or("missing original correlation")?
                .to_owned(),
            operation: d.operation().to_owned(),
            arguments_sha256: digest(&cbor(&d.intent["args"])?),
            consumer: b.browser_executor.clone(),
            adapter: d.surface.clone(),
            binding: b.clone(),
            revision: registration.revision().to_owned(),
            code_generation: registration.code_generation(),
            delegation_generation: registration.delegation_generation(),
            grant_epoch: epoch,
            prepared_at: d.prepared_at,
            terminal_at,
            accepted,
            status: if !accepted {
                "rejected".into()
            } else {
                outcome.unwrap()["status"]
                    .as_str()
                    .ok_or("missing outcome status")?
                    .to_owned()
            },
            tab_id,
            nav_seq: result.and_then(|v| v["nav_seq"].as_u64()),
            policy: if accepted
                && outcome.is_some_and(|o| o["status"] == "succeeded")
                && (d.operation() == "browser.keep"
                    || result
                        .and_then(|r| r["url"].as_str())
                        .is_some_and(|u| work.config.permits(u)))
            {
                BrowserPolicyOutcome::AllowedByAuthenticatedAdapter
            } else {
                BrowserPolicyOutcome::Unattested
            },
        })
    }
}
