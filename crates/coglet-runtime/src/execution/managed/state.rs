use super::*;

impl ManagedState {
    pub(in crate::execution) fn work_install_binding(&self) -> Value {
        json!({"identity":self.identity,"install_receipt":self.install_receipt,"install_scope":self.install_scope})
    }

    pub(in crate::execution) fn validate_original_binding(&self, latest: &Self) -> Result<()> {
        if self.identity != latest.identity
            || self.install_receipt != latest.install_receipt
            || self.install_scope != latest.install_scope
        {
            return Err("original WAL install binding differs from recovered state".into());
        }
        Ok(())
    }

    pub(in crate::execution) fn identity(&self) -> &Value {
        &self.identity
    }

    pub(in crate::execution) fn validate_code_history(
        &self,
        segments: &[trace::CompletedSegment],
    ) -> Result<()> {
        let mut commit = self
            .identity
            .get("live_commit")
            .or_else(|| self.identity.pointer("/initial/statement/new"))
            .or_else(|| self.identity.pointer("/update/statement/new"))
            .ok_or("missing install code pin")?;
        let mut generation = identity_generation(&self.identity);
        let mut ids = std::collections::BTreeSet::new();
        let mut router = self
            .identity
            .pointer("/policy_admission/router")
            .or_else(|| self.identity.pointer("/initial/signer"))
            .or_else(|| self.identity.get("router"))
            .and_then(Value::as_str);
        for revision in segments.iter().filter_map(|s| s.code_revision.as_ref()) {
            if revision.patch.is_some() {
                let signer = revision.router.as_deref().ok_or("missing patch router")?;
                if router.is_some_and(|r| r != signer) {
                    return Err("recovered patch router differs from installed authority".into());
                }
                router = Some(signer);
            }
            let next_generation = revision.generation()?;
            if next_generation <= generation || !ids.insert(&revision.operation_id) {
                return Err("recovered code generation/operation did not advance".into());
            }
            let saved = self
                .operations
                .get(&revision.operation_id)
                .ok_or("missing code operation receipt")?;
            if saved.intent != revision.intent
                || saved.scope.as_ref() != Some(&revision.scope)
                || saved.receipt["state"] != "applied"
            {
                return Err("recovered code receipt differs from transition".into());
            }
            generation = next_generation;
            commit = revision.code_pin();
        }
        if commit != &self.live_commit
            || self.operations.iter().any(|(id, op)| {
                op.scope.as_ref().is_some_and(|s| {
                    s.method == "manage.patch"
                        || crate::retired_method::RetiredMethod::parse(&s.method)
                            == Some(crate::retired_method::RetiredMethod::CodePush)
                }) && op.receipt["state"] == "applied"
                    && !ids.contains(id)
            })
        {
            return Err("recovered live code lacks exact transition custody".into());
        }
        Ok(())
    }

    pub(in crate::execution) fn validate(&self) -> Result<()> {
        self.validate_emergency()?;
        if !self.identity.is_object() || (self.running && self.cancellation_pending) {
            return Err("invalid recovered managed lifecycle".into());
        }
        if self.live_commit.as_str().is_some_and(|s| s.len() == 64) {
            let s = self.live_commit.as_str().unwrap();
            if !s
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err("invalid recovered code tree".into());
            }
        } else {
            validate("hub-oid", &self.live_commit)?;
        }
        validate("hub-mutation-receipt", &self.install_receipt)?;
        if self.install_receipt["state"] != "applied" || self.install_receipt["step"] != 0 {
            return Err("invalid recovered managed install receipt".into());
        }
        let pin = self
            .identity
            .get("live_commit")
            .or_else(|| self.identity.pointer("/initial/statement/new"))
            .or_else(|| self.identity.pointer("/update/statement/new"));
        if pin != Some(&self.live_commit)
            && !self.operations.values().any(|op| {
                op.scope.as_ref().is_some_and(|s| {
                    s.method == "manage.patch"
                        || crate::retired_method::RetiredMethod::parse(&s.method)
                            == Some(crate::retired_method::RetiredMethod::CodePush)
                }) && op.receipt["state"] == "applied"
            })
        {
            return Err("recovered managed live commit differs from install identity".into());
        }
        for (id, saved) in &self.operations {
            validate("correlation-id", &json!(id))?;
            validate("hub-mutation-receipt", &saved.receipt)?;
            if saved.receipt["operation_id"] != *id
                || saved.intent.len() != 64
                || !saved
                    .intent
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            {
                return Err("invalid recovered lifecycle operation receipt".into());
            }
        }
        if self.operations.len() > OPERATION_LEDGER {
            return Err("invalid recovered lifecycle receipt bound".into());
        }
        Ok(())
    }
}
