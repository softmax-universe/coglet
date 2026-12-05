//! Projection from retained authenticated dispatch only, no guest evidence input.
use super::*;
use crate::browser_work::{BrowserOperationEvidence, BrowserPolicyOutcome, BrowserRegistration};
impl RuntimeService {
    /// Local audit evidence only. Current grants/delegation and exact work joins
    /// are separate checks; this method deliberately confers no success authority.
    pub fn browser_operation_evidence(
        &self,
        registration: &BrowserRegistration,
        action_id: &str,
    ) -> Result<BrowserOperationEvidence> {
        // Existing Dispatch records authenticate adapter receipts, but do not
        // retain an admission-time browser binding/artifact observation or a
        // qualified private snapshot transport. Never relabel an old dispatch
        // with the caller's CURRENT registration. Until that admission path
        // exists this projection is intentionally unavailable, even for success.
        crate::browser_work::require_browser_private_transport()?;
        self.check_browser_registration(registration)?;
        let b = registration.binding();
        let d = self
            .state
            .dispatches
            .get(action_id)
            .ok_or("unavailable: no retained browser dispatch")?;
        d.validate(action_id, &self.state.runtime, &self.catalog)?;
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
            policy: BrowserPolicyOutcome::Unattested,
        })
    }
}
