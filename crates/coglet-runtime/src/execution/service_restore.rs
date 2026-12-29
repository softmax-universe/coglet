//! Validation of restored coordinator state against retained history.

use super::*;

impl RuntimeService {
    /// Validate a saved WAL state against the configured pins and the exact
    /// journal. Shared by `open` and by database recovery reload, so a state
    /// published by a collaborator is checked as strictly as a restart.
    pub(super) fn restore(
        store: &DurableStore,
        configured_setup: &Value,
        saved: &Value,
        catalog: &TrustedExtensionCatalog,
        configured_reads: &BTreeMap<String, supervisor_reads::SupervisorReadRecord>,
    ) -> Result<ServiceState> {
        let historical = legacy_version(&saved["runtime"]["manifest"]["version"]);
        historical_scope(historical, || {
            hash_upgrade::recovering_manage_scope(|| {
                Self::restore_inner(store, configured_setup, saved, catalog, configured_reads)
            })
        })
    }

    pub(super) fn restore_inner(
        store: &DurableStore,
        configured_setup: &Value,
        saved: &Value,
        catalog: &TrustedExtensionCatalog,
        configured_reads: &BTreeMap<String, supervisor_reads::SupervisorReadRecord>,
    ) -> Result<ServiceState> {
        let mut state: ServiceState =
            serde_json::from_value(saved.clone()).map_err(|e| e.to_string())?;
        Self::validate_work_origins(&state, store.record_heads())?;
        Self::validate_work_admissions(&state, Some(store.record_heads()))?;
        if state.work_retirements.len() > 256 {
            return Err("Work retirement custody full".into());
        }
        for (request, binding) in &state.work_retirements {
            binding.validate(&state, catalog)?;
            if binding.request_id()? != request {
                return Err("original Work barrier key mismatch".into());
            }
        }
        if state.browser_custody.contained && !cfg!(feature = "private-ownership-foundation") {
            return Err("browser private containment unavailable in this build".into());
        }
        if state.catalog_pin.as_deref() != catalog.pin() {
            return Err("recovery extension catalog pin differs from configuration".into());
        }
        if state.contract_profile != catalog.contract_profile() {
            return Err("recovery contract profile differs from configuration".into());
        }
        if state.runtime.contract_profile != state.contract_profile
            || state.router.contract_profile() != state.contract_profile
        {
            return Err(
                "recovery runtime/router contract profiles differ from configuration".into(),
            );
        }
        if state.supervisor_reads.len() != configured_reads.len()
            || state.supervisor_reads.iter().any(|(id, r)| {
                configured_reads
                    .get(id)
                    .is_none_or(|c| c.request != r.request)
            })
        {
            return Err("recovery supervisor read plan differs from configuration".into());
        }
        state.router.validate_recovered()?;
        if let Some(router) = &state.mail_router {
            router.validate_recovered(
                state.runtime.manifest["id"]
                    .as_str()
                    .ok_or("missing coglet id")?,
            )?;
        }
        #[cfg(feature = "device")]
        state.receiver.validate()?;
        // Only the manifest version may differ from the configured root. All
        // other root bytes, code pins and pending-state inputs remain exact.
        let mut root = configured_setup.clone();
        let stored_root = state
            .completed_segments
            .first()
            .map(|s| &s.initial_setup)
            .unwrap_or(&state.runtime.initial_setup);
        if legacy_version(&stored_root["manifest"]["version"]) {
            if hash_upgrade::current_version(&stored_root["manifest"]["version"])?
                != root["manifest"]["version"]
            {
                return Err("recovery ABI version mapping differs".into());
            }
            root["manifest"]["version"] = stored_root["manifest"]["version"].clone();
        }
        let offset = Self::validate_segments(&state, &root, store)?;
        state.runtime.records = record_history::RecordHistory::adopt(store.history(offset));
        let code_files = |runtime: &Runtime| {
            runtime
                .files
                .files()
                .iter()
                .filter(|(path, _)| path.starts_with("/code/"))
                .map(|(p, b)| (p.clone(), b.clone()))
                .collect::<BTreeMap<_, _>>()
        };
        let live_configured = Runtime::from_fixture(&state.runtime.initial_setup)?;
        if state.runtime.manifest != live_configured.manifest
            || code_files(&state.runtime) != code_files(&live_configured)
        {
            return Err("recovery code/manifest pins differ from configuration".into());
        }
        state.runtime.validate_recovered(store, offset)?;
        Self::validate_dispatches(&state, catalog)?;
        state
            .speech_temporal
            .validate(&state.surface_epochs, &state.runtime.manifest["id"])?;
        if let Some(staged) = &state.staged_boundary {
            let mut derived = state.runtime.clone();
            derived.apply_boundary_changes(&staged.changes)?;
            // Router sequences may already have been reserved after apply.
            derived.next_source_seq = staged.runtime.next_source_seq;
            // Attempt intent belongs to the coordinator, not the applied
            // boundary snapshot. It cannot change any boundary bytes.
            derived.unresolved_attempt = staged.runtime.unresolved_attempt.clone();
            if serde_json::to_value(&derived).map_err(|e| e.to_string())?
                != serde_json::to_value(&staged.runtime).map_err(|e| e.to_string())?
            {
                return Err("recovered staged boundary state mismatch".into());
            }
        }
        // This is a new mutable staging projection, not a historical journal
        // rewrite. Preserve request/scope/intent and original WAL frames; only
        // future records emit canonical method spelling for acknowledged bytes.
        if let Some(staged) = &mut state.staged_boundary {
            for change in &mut staged.changes {
                if change["method"] == "debug.write" {
                    change["method"] = json!("manage.write");
                }
            }
        }
        let effective = state
            .staged_boundary
            .as_ref()
            .map_or(&state.runtime, |s| &s.runtime);
        guest_read::validate_attempt_transfer(
            state
                .completed_segments
                .last()
                .map(|segment| &segment.final_read_attempts)
                .unwrap_or(&guest_read::Attempts::new()),
            &state.guest_read_attempts,
            &effective.reads,
        )?;
        for (id, payload) in &state.guest_read_preparations {
            guest_read::validate_reply(payload)?;
            if payload["id"] != *id
                || payload["ok"] != true
                || !state.guest_read_attempts.contains_key(id)
            {
                return Err("invalid private guest read preparation".into());
            }
        }
        // Decode the configured root only during recovery, not for the entire
        // lifetime of every live service. Initial inbox reservations still use
        // the original configured files, not the current segment's files.
        let configured = Runtime::from_fixture(configured_setup)?;
        Self::validate_source_reservations(&state, &configured, store.record_heads())?;
        Self::validate_queued_wakes(&state)?;
        Self::validate_private_events(&state)?;
        Self::attempted_ordinals(&state)?;
        if let Some(managed) = &state.managed {
            managed.policy_validate(&state, store.record_heads())?;
        }
        Self::check_work_inputs(
            &state,
            &state.router.events().cloned().collect::<Vec<_>>(),
            &json!({"boundary":[]}),
        )?;
        Ok(state)
    }
}
