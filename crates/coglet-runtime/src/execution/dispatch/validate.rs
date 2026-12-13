use super::*;

impl Dispatch {
    #[cfg(feature = "device")]
    pub(in crate::execution) fn browser_success_result(&self) -> Result<&Value> {
        if self.browser_work.is_none()
            || self.accept.as_ref().is_none_or(|v| v["accepted"] != true)
            || self
                .outcome
                .as_ref()
                .is_none_or(|v| v["status"] != "succeeded")
            || self.terminal_at.is_none()
        {
            return Err("unavailable: authenticated browser operation not successful".into());
        }
        Ok(&self.outcome.as_ref().unwrap()["result"])
    }
    pub(in crate::execution) fn retained_until(&self) -> u64 {
        self.intent["deadline"]
            .as_u64()
            .unwrap_or(0)
            .max(self.terminal_at.unwrap_or(0))
            .saturating_add(86_400_000_000)
    }
    pub(in crate::execution) fn operation(&self) -> &str {
        self.intent["capability"].as_str().unwrap_or_default()
    }
    pub(in crate::execution) fn matches_tool_result(&self, surface: &str, args: &Value) -> bool {
        self.surface == surface
            && self.accept.as_ref().is_none_or(|v| v["accepted"] != false)
            && self.intent["capability"] == "speech.tool_result"
            && self.intent["args"]["session"] == args["session"]
            && self.intent["args"]["call"] == args["call"]
    }
    pub(in crate::execution) fn validate(
        &self,
        id: &str,
        runtime: &Runtime,
        catalog: &TrustedExtensionCatalog,
    ) -> Result<()> {
        self.validate_kind(id, runtime, catalog, false)
    }
    pub(in crate::execution) fn validate_kind(
        &self,
        id: &str,
        runtime: &Runtime,
        catalog: &TrustedExtensionCatalog,
        incoming: bool,
    ) -> Result<()> {
        if self.retention_retired_at.is_some_and(|at| {
            !self.stopped
                || at < self.prepared_at
                || at
                    < self.intent["deadline"]
                        .as_u64()
                        .unwrap_or(u64::MAX)
                        .saturating_add(86_400_000_000)
        }) {
            return Err("invalid retained dispatch retirement".into());
        }
        runtime.contract_profile.validate("action", &self.intent)?;
        validate("surface-id", &json!(self.surface))?;
        if self.intent["id"] != id
            || self.intent["coglet"] != runtime.manifest["id"]
            || (!incoming && !runtime.ledger["actions"].contains(id))
        {
            return Err("invalid recovered dispatch identity".into());
        }
        if !incoming
            && runtime
                .pending_actions
                .get(id)
                .is_some_and(|action| action != &self.intent)
        {
            return Err("recovered dispatch differs from committed ABI intent".into());
        }
        let raw = hex::decode(&self.envelope_hex).map_err(|e| e.to_string())?;
        let envelope: Value =
            crate::profile_codec::decode(runtime.contract_profile.rule("surface-message"), &raw)?
                .deserialized()
                .map_err(|e| e.to_string())?;
        let mut original = envelope["body"]["action"].clone();
        original["deadline"] = self.intent["deadline"].clone();
        if envelope["type"] != "act" || original != self.intent || cbor(&envelope)? != raw {
            return Err("recovered translated envelope changed intent".into());
        }
        if let Some(accept) = &self.accept {
            self.check_accept(accept)?;
        }
        if let Some(outcome) = &self.outcome {
            self.check_outcome(outcome, catalog)?;
        }
        Ok(())
    }
    /// Retained bytes for one writer-bound continuation poll, not redispatch.
    #[cfg(feature = "device")]
    pub(in crate::execution) fn browser_poll_bytes(
        &self,
        request: &str,
        now: u64,
    ) -> Result<Vec<u8>> {
        self.check_browser_poll_authority(request, now)?;
        hex::decode(&self.envelope_hex).map_err(|_| "invalid retained browser envelope".into())
    }
    /// Read-only final native authority check: do not decode/allocate the
    /// already-validated envelope while physical publication custody is held.
    #[cfg(feature = "device")]
    pub(in crate::execution) fn check_browser_poll_authority(
        &self,
        request: &str,
        now: u64,
    ) -> Result<()> {
        if self.stopped
            || self.accept.is_some()
            || self.terminal_at.is_some()
            || self
                .browser_work
                .as_ref()
                .is_none_or(|w| w.request["request"] != request)
            || self.intent["deadline"].as_u64().is_none_or(|d| now >= d)
        {
            return Err("permission_denied: browser dispatch publication fenced".into());
        }
        Ok(())
    }
    #[cfg(feature = "device")]
    pub(in crate::execution) fn check_receipt_link(
        &self,
        session: &SurfaceSession,
        catalog: &TrustedExtensionCatalog,
    ) -> Result<()> {
        if self.surface != session.surface()
            || !session.permits_transport_operation(self.operation())
        {
            return Err("receipt from wrong authenticated adapter/operation".into());
        }
        if !session.extensions_enabled() && catalog.is_extension_operation(self.operation()) {
            return Err("extension receipt unavailable at negotiated 0.1".into());
        }
        if catalog.single_owner(self.operation()) {
            session.check_single_owner(self.intent["coglet"].as_str().ok_or("missing owner")?)?;
        }
        Ok(())
    }
    pub(in crate::execution) fn check_accept(&self, body: &Value) -> Result<()> {
        validate("action-accept", body)?;
        if body["id"] != self.intent["id"]
            || body["correlation_id"] != self.intent["correlation_id"]
        {
            return Err("accept identity/correlation mismatch".into());
        }
        Ok(())
    }
    pub(in crate::execution) fn check_outcome(
        &self,
        body: &Value,
        catalog: &TrustedExtensionCatalog,
    ) -> Result<()> {
        validate("action-outcome", body)?;
        if self.accept.as_ref().is_none_or(|a| a["accepted"] != true)
            || body["id"] != self.intent["id"]
            || body["correlation_id"] != self.intent["correlation_id"]
        {
            return Err("outcome has no authenticated admission".into());
        }
        if body["status"] == "succeeded" {
            let op = self.intent["capability"].as_str().unwrap();
            catalog.check(op, "action", true, &body["result"])?;
        }
        Ok(())
    }
}
