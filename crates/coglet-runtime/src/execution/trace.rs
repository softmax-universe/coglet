//! Offline archive validation is NOT guest re-execution or archive authentication.
//! It calculates host calls/ledgers and checks attributed guest filesystem deltas.
//! Use Runtime::replay with an independently pinned engine/program for replay.
use super::*;
use crate::ContractProfileExt;

/// An observed transition checker, never a Wasm engine. Only private recovery
/// and original detached-return validation accept recorded deltas; it cannot
/// be selected as the live guest engine.
struct ObservedTransition<'a>(&'a Value);
#[cfg(test)]
thread_local! {
    pub(crate) static OBSERVED_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
impl Engine for ObservedTransition<'_> {
    fn execute(&mut self, _: &Value, host: &mut StepHost) -> Result<EngineReport> {
        #[cfg(test)]
        OBSERVED_STEPS.with(|count| count.set(count.get() + 1));
        let record = self.0;
        // ABI 0.2 projections keep `db-host-call`s only as audit entries: the
        // database is never consulted when host state is re-derived. Ordinary
        // calls (including their JSON arguments) are re-executed exactly.
        let database = database_version(&record["version"]);
        for call in record["calls"].as_array().ok_or("missing calls")? {
            if database && call["op"] == "db" {
                continue;
            }
            if *call == json!({"op":"read","result":1}) {
                if host.read_context.is_none() {
                    return Err("read call outside ABI 1.2".into());
                }
                host.calls.push(call.clone());
                continue;
            }
            let raw = if let Some(raw) = call["argument_hex"].as_str() {
                hex::decode(raw).map_err(|e| e.to_string())?
            } else {
                cbor(&call["argument"])?
            };
            let result = host.import(call["op"].as_str().ok_or("missing op")?, &raw)?;
            if call["result"] != result || host.calls.last() != Some(call) {
                return Err("archive host call result mismatch".into());
            }
        }
        if record["status"] == "committed" {
            let output = Snapshot::new(
                serde_json::from_value(record["output_files"].clone())
                    .map_err(|e| e.to_string())?,
            )?;
            // Host-owned bytes must come only from the calculated imports, not
            // from arbitrary output injection. Code is pinned for the segment.
            for (path, bytes) in output.files() {
                if host.files.files().get(path) != Some(bytes) {
                    host.guest_write(path, &hex::decode(bytes).map_err(|e| e.to_string())?)?;
                }
            }
            let removed: Vec<_> = host
                .files
                .files()
                .keys()
                .filter(|path| !output.files().contains_key(*path))
                .cloned()
                .collect();
            let mut files = host.files.files().clone();
            for path in removed {
                if !path.starts_with("/data/") || crate::filesystem::reserved_collision(&path) {
                    return Err("archive guest deletion violates mount permissions".into());
                }
                files.remove(&path);
            }
            let cache = host.files.3.clone();
            host.files = Snapshot::new(files)?;
            // Only guest-writable files were changed/removed above.
            host.files.3 = cache;
            if host.files != output {
                return Err("archive output mismatch".into());
            }
        }
        Ok(EngineReport {
            usage: record["usage"].clone(),
            failure: record.get("failure").cloned(),
        })
    }
}

/// Content-addressed exact `db-step-record` bytes whose projection equals `record`.
fn exact_database_record_bytes(
    blobs: &serde_json::Map<String, Value>,
    record: &Value,
    profile: crate::ContractProfile,
) -> Result<Vec<u8>> {
    let mut found = None;
    for (hash, bytes) in blobs {
        let Some(hex_text) = bytes.as_str() else {
            continue;
        };
        let Ok(raw) = hex::decode(hex_text) else {
            continue;
        };
        if hex::encode(&raw) != hex_text || hash != &digest(&raw) {
            continue;
        }
        let Ok(projection) = crate::journal::database_projection_with_profile(&raw, profile) else {
            continue;
        };
        if projection != *record {
            continue;
        }
        if found.is_some() {
            return Err("duplicate exact database record bytes".into());
        }
        found = Some(raw);
    }
    found.ok_or_else(|| "missing exact lossless database record bytes".into())
}

/// Internal segment cutoffs refer to the same exclusively owned WAL. Old
/// records remain immutable; one state transaction promotes all coordinator
/// metadata without opening a second writable owner or dropping receipts.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CompletedSegment {
    pub(super) initial_setup: std::sync::Arc<Value>,
    pub(super) trace_id: Value,
    pub(super) end: usize,
    #[serde(default)]
    pub(super) successor_trace: Option<Value>,
    #[serde(default)]
    pub(super) code_revision: Option<CodeRevision>,
    #[serde(default)]
    pub(super) hash_upgrade: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) final_read_attempts: guest_read::Attempts,
}

impl RuntimeService {
    pub(super) fn validate_segments(
        state: &ServiceState,
        root: &Value,
        store: &DurableStore,
    ) -> Result<usize> {
        let heads = store.record_heads();
        let mut expected: std::sync::Arc<Value> = root.clone().into();
        let mut offset = 0;
        let base = state.checkpoint.as_ref();
        let mut time_floor = base.map_or(0, |b| b.time);
        let mut source_floor = base.map_or(0, |b| b.source_seq);
        let mut seen = std::collections::BTreeSet::new();
        if let Some(managed) = &state.managed {
            managed.validate_code_history(&state.completed_segments)?;
        } else if state
            .completed_segments
            .iter()
            .any(|s| s.code_revision.is_some())
        {
            return Err("uninstalled code transition".into());
        }
        let empty = guest_read::Attempts::new();
        let mut initial_attempts = &empty;
        for segment in &state.completed_segments {
            validate("correlation-id", &segment.trace_id)?;
            if !seen.insert(segment.trace_id.as_str().unwrap())
                || segment.initial_setup != expected
                || segment.end < offset
                || (segment.end == offset
                    && segment.code_revision.is_none()
                    && !segment.hash_upgrade)
                || (segment.hash_upgrade && segment.code_revision.is_some())
                || segment.end > heads.len()
            {
                return Err("invalid recovered segment header/cutoff/identity".into());
            }
            let records = store.each_record(offset..segment.end);
            let old = Runtime::reconstruct_each(&segment.initial_setup, records)?;
            guest_read::validate_attempt_transfer(
                initial_attempts,
                &segment.final_read_attempts,
                &old.reads,
            )?;
            initial_attempts = &segment.final_read_attempts;
            if heads
                .get(offset)
                .filter(|_| offset < segment.end)
                .is_some_and(|r| r["logical_time"].as_u64().is_none_or(|t| t < time_floor))
            {
                return Err("segment journal clock precedes predecessor".into());
            }
            time_floor = time_floor.max(old.time);
            source_floor = source_floor.max(old.next_source_seq);
            if (segment.code_revision.is_none() && !segment.hash_upgrade && !old.sealed)
                || old
                    .trace_id
                    .as_ref()
                    .is_some_and(|id| id != &segment.trace_id)
            {
                return Err("completed segment lacks matching durable seal".into());
            }
            let next_id = segment
                .successor_trace
                .as_ref()
                .or_else(|| {
                    state
                        .completed_segments
                        .iter()
                        .find(|s| s.end > segment.end)
                        .map(|s| &s.trace_id)
                        .or(state.runtime.trace_id.as_ref())
                })
                .ok_or("missing successor trace identity")?;
            expected = if segment.hash_upgrade {
                old.hash_successor(next_id)?.initial_setup
            } else {
                historical_scope(legacy_version(&old.manifest["version"]), || {
                    if let Some(revision) = &segment.code_revision {
                        revision.successor(&old, next_id).map(|r| r.initial_setup)
                    } else {
                        old.start_segment(next_id).map(|r| r.initial_setup)
                    }
                })?
            };
            offset = segment.end;
        }
        if state.runtime.initial_setup != expected
            || state.runtime.time < time_floor
            || state.runtime.next_source_seq < source_floor
            || heads
                .get(offset)
                .is_some_and(|r| r["logical_time"].as_u64().is_none_or(|t| t < time_floor))
            || state
                .runtime
                .trace_id
                .as_ref()
                .is_some_and(|id| seen.contains(id.as_str().unwrap_or("")))
        {
            return Err(
                "recovered initial snapshot/header differs from configuration/segment chain".into(),
            );
        }
        Ok(offset)
    }

    /// Atomically start a fresh trace-local chain after a durable seal. Keeps
    /// router ordinals, pending wakes, dispatch receipts, leases, lifetime IDs,
    /// source reservations and epoch clock in the same exclusively locked WAL.
    pub fn start_segment(&mut self, trace_id: &Value) -> Result<()> {
        self.guard_gateway_successor()?;
        if !self.store.is_healthy() || self.state.staged_boundary.is_some() {
            return Err("segment transfer requires healthy WAL and no staged boundary".into());
        }
        if self
            .state
            .completed_segments
            .iter()
            .any(|s| &s.trace_id == trace_id)
        {
            return Err("segment trace identity already used".into());
        }
        let mut next = self.state.clone();
        let runtime = next.runtime.start_segment(trace_id)?;
        next.completed_segments.push(CompletedSegment {
            initial_setup: next.runtime.initial_setup.clone(),
            trace_id: next
                .runtime
                .trace_id
                .clone()
                .ok_or("missing predecessor trace ID")?,
            end: self.store.record_count(),
            successor_trace: Some(trace_id.clone()),
            code_revision: None,
            hash_upgrade: false,
            final_read_attempts: next.guest_read_attempts.clone(),
        });
        next.runtime = runtime;
        self.store.commit(
            &serde_json::to_value(&next).map_err(|e| e.to_string())?,
            None,
        )?;
        self.state = next;
        #[cfg(feature = "native-engine")]
        {
            self.native = None;
        }
        Ok(())
    }

    /// Copy WAL-verbatim ABI 0.2 record bytes into the archive blob map. The
    /// JSON projection is never the export authority.
    fn bind_exact_database_records(
        runtime: &mut Runtime,
        store: &crate::DurableStore,
        offset: usize,
        end: usize,
    ) -> Result<()> {
        for index in offset..end {
            let Some(raw) = store.database_record_bytes(index) else {
                continue;
            };
            let record = store
                .head(index)
                .ok_or("missing WAL record for exact database bytes")?;
            if record.get("step").is_none() {
                continue;
            }
            // Content-address the verbatim record. record_hash is the ABI hash
            // over the unhashed map and is not the blob key.
            let hash = digest(&raw);
            let hex_text = hex::encode(&raw);
            if let Some(existing) = runtime.retained_blobs.get(&hash)
                && existing != &json!(hex_text)
            {
                return Err("exact database record bytes conflict with a retained blob".into());
            }
            runtime.retained_blobs.insert(hash, json!(hex_text));
        }
        Ok(())
    }

    /// Reexecute a stored segment when the service has no detached reservation.
    #[cfg(feature = "native-engine")]
    pub fn replay_guest_read_segment(&self, trace_id: &Value) -> Result<Vec<String>> {
        // Detached native entry can hold WAMR while waiting for this service's
        // coordinator, even before it writes an unresolved-attempt fence.
        if self.detached_execution {
            return Err("runtime execution already reserved".into());
        }
        let trace = self.private_guest_read_trace(trace_id)?;
        Runtime::reexecute_guest_read_archive(&trace, self.state.contract_profile)
    }

    /// Trusted in-process archive custody only. The caller supplies its
    /// existing private-data authorization for this coglet and trace before any
    /// bytes leave the service. No daemon method or generic export uses this.
    /// The recipient needs an independently authenticated digest of the bytes.
    #[cfg(feature = "native-engine")]
    pub fn export_guest_read_archive(
        &self,
        trace_id: &Value,
        authorize: &dyn Fn(&Value, &Value) -> Result<()>,
    ) -> Result<Vec<u8>> {
        validate("correlation-id", trace_id)?;
        authorize(&self.state.runtime.manifest["id"], trace_id)?;
        cbor(&self.private_guest_read_trace(trace_id)?)
    }

    #[cfg(feature = "native-engine")]
    fn private_guest_read_trace(&self, trace_id: &Value) -> Result<Value> {
        self.require_uncontained_browser_export()?;
        if !self.store.is_healthy() || self.state.runtime.unresolved_attempt.is_some() {
            return Err("runtime requires recovery before guest read archive".into());
        }
        let mut offset = 0;
        let empty = guest_read::Attempts::new();
        let mut initial_attempts = &empty;
        for segment in &self.state.completed_segments {
            if &segment.trace_id == trace_id {
                let runtime = Runtime::reconstruct(
                    &segment.initial_setup,
                    &self.store.records()[offset..segment.end],
                )?;
                return runtime.export_private_guest_read_trace(
                    trace_id,
                    initial_attempts,
                    &segment.final_read_attempts,
                );
            }
            offset = segment.end;
            initial_attempts = &segment.final_read_attempts;
        }
        if self.state.runtime.trace_id.as_ref() != Some(trace_id)
            || self.state.staged_boundary.is_some()
            || !self.state.guest_read_preparations.is_empty()
        {
            return Err("unknown or unquiesced guest read segment".into());
        }
        let runtime = Runtime::reconstruct(
            &self.state.runtime.initial_setup,
            &self.store.records()[offset..],
        )?;
        runtime.export_private_guest_read_trace(
            trace_id,
            initial_attempts,
            &self.state.guest_read_attempts,
        )
    }

    /// Export a retained sealed predecessor. Caller separately authorizes
    /// private-data release and authenticates the cutoff and complete header.
    pub fn export_segment(&self, trace_id: &Value) -> Result<Value> {
        self.require_uncontained_browser_export()?;
        if !self.store.is_healthy() {
            return Err("WAL requires recovery before segment export".into());
        }
        let mut offset = 0;
        for segment in &self.state.completed_segments {
            if &segment.trace_id == trace_id {
                let mut runtime = Runtime::reconstruct(
                    &segment.initial_setup,
                    &self.store.records()[offset..segment.end],
                )?;
                runtime.retained_blobs = self.state.runtime.retained_blobs.clone();
                Self::bind_exact_database_records(&mut runtime, &self.store, offset, segment.end)?;
                return historical_scope(legacy_version(&runtime.manifest["version"]), || {
                    runtime.export_trace(trace_id)
                });
            }
            offset = segment.end;
        }
        Err("unknown completed segment".into())
    }

    /// Export all durable state through this serialized cutoff. Caller must
    /// authorize private-data release and authenticate cutoff/completeness. Any
    /// staged applied boundary is first sealed in the WAL, without a guest wake.
    /// A resulting sealed trace cannot resume until explicitly segmented.
    pub fn export_trace(&mut self, trace_id: &Value, logical_time: u64) -> Result<Value> {
        if self.state.browser_custody.contained {
            return Err("permission_denied".into());
        }
        if guest_read::selected(&self.state.runtime.manifest) {
            return Err("guest read archive is private".into());
        }
        if self.state.runtime.unresolved_attempt.is_some() {
            return Err("unresolved attempt prevents complete export".into());
        }
        if !self.store.is_healthy() {
            return Err("runtime requires WAL recovery before export".into());
        }
        validate("correlation-id", trace_id)?;
        if logical_time < self.state.runtime.time {
            return Err("export cutoff clock rollback".into());
        }
        if self.state.staged_boundary.is_some() {
            self.seal_boundary(trace_id, logical_time, &[])?;
        }
        let offset = self
            .state
            .completed_segments
            .last()
            .map(|segment| segment.end)
            .unwrap_or(0);
        Self::bind_exact_database_records(
            &mut self.state.runtime,
            &self.store,
            offset,
            self.store.record_count(),
        )?;
        self.state.runtime.export_trace(trace_id)
    }
}

impl Runtime {
    /// Verify one authenticated observation on an already validated live prefix.
    /// The original coordinator fence is checked before this private clone is
    /// made; clearing it here never permits a second guest attempt.
    pub(super) fn observed_successor(&self, record: &Value) -> Result<Self> {
        let mut runtime = self.clone();
        runtime.unresolved_attempt = None;
        let actual = runtime.step(record, &mut ObservedTransition(record))?;
        if actual["journal"] != *record {
            return Err("recovered step mismatch".into());
        }
        Ok(runtime)
    }

    pub(super) fn reconstruct(initial: &Value, records: &[Value]) -> Result<Self> {
        Self::reconstruct_each(initial, records)
    }

    /// [`reconstruct`](Self::reconstruct) without all records in memory at once:
    /// each is rebuilt for its own step only.
    pub(super) fn reconstruct_each<R: std::borrow::Borrow<Value>>(
        initial: &Value,
        records: impl IntoIterator<Item = R>,
    ) -> Result<Self> {
        historical_scope(legacy_version(&initial["manifest"]["version"]), || {
            Self::reconstruct_inner(initial, records)
        })
    }

    fn reconstruct_inner<R: std::borrow::Borrow<Value>>(
        initial: &Value,
        records: impl IntoIterator<Item = R>,
    ) -> Result<Self> {
        let mut runtime = Self::from_fixture(initial)?;
        for record in records {
            let record: &Value = record.borrow();
            if record.get("step").is_some() {
                let actual = runtime.step(record, &mut ObservedTransition(record))?;
                if actual["journal"] != *record {
                    return Err("recovered step mismatch".into());
                }
            } else {
                let actual = runtime.seal_boundary_inner(
                    &record["trace_id"],
                    record["logical_time"].as_u64().ok_or("boundary time")?,
                    record["boundary"].as_array().ok_or("boundary changes")?,
                )?;
                if actual != *record {
                    return Err("recovered boundary mismatch".into());
                }
            }
        }
        Ok(runtime)
    }

    /// Validate all required header fields/blobs, replay host transitions and
    /// reconstruct pending work. No guest execution, dispatch or live lookup.
    /// Caller separately verifies authorization, admission signatures and cutoff.
    /// ABI 0.2 archives (`database::db-trace`) additionally require content-addressed
    /// exact `db-step-record` bytes; the JSON projection is not the authority.
    pub fn import_trace(trace: &Value) -> Result<Self> {
        Self::import_trace_with_profile(trace, crate::ContractProfile::Surface01)
    }

    /// Trusted caller selects local rules; no archive or peer field can opt in.
    pub fn import_trace_with_profile(
        trace: &Value,
        profile: crate::ContractProfile,
    ) -> Result<Self> {
        // Both local name profiles use the current ABI hash identity.
        // Legacy 0.x archives are not public replay inputs.
        let database = trace.get("version") == Some(&json!("1.1"));
        if database {
            return Self::import_database_trace(trace, profile);
        }
        if trace["version"] == guest_read::VERSION {
            return Err("guest read archive requires private replay".into());
        }
        profile.validate("trace", trace)?;
        Self::import_archive(trace, "manifest", profile)
    }

    /// Reexecute a private archive with no WAL, adapters, or live authority.
    /// The caller authenticates and authorizes the cutoff digest out of band.
    #[cfg(feature = "native-engine")]
    pub fn replay_guest_read_archive(
        bytes: &[u8],
        authorized_digest: &str,
        profile: crate::ContractProfile,
    ) -> Result<Vec<String>> {
        if digest(bytes) != authorized_digest {
            return Err("private archive digest mismatch".into());
        }
        let trace: Value = coglet_types::decode_profile(bytes)?
            .deserialized()
            .map_err(|_| "invalid private archive")?;
        Self::reexecute_guest_read_archive(&trace, profile)
    }

    #[cfg(feature = "native-engine")]
    fn reexecute_guest_read_archive(
        trace: &Value,
        profile: crate::ContractProfile,
    ) -> Result<Vec<String>> {
        if trace["version"] != guest_read::VERSION {
            return Err("private archive requires ABI 1.2".into());
        }
        guest_read::validate_trace(profile, trace)?;
        let observed = Self::import_archive(trace, "guest-read-manifest", profile)?;
        let mut runtime = Self::from_fixture(&observed.initial_setup)?;
        let wasm = hex::decode(&runtime.files.files()["/code/bin/step.wasm"])
            .map_err(|_| "invalid pinned guest code")?;
        let mut engine = super::native_engine::NativeEngine::with_profile(
            wasm,
            &runtime.manifest["budgets"],
            8 * 1024 * 1024,
            64 * 1024,
            true,
        )?;
        let hashes = runtime.replay_in_place(observed.records.as_slice(), &mut engine)?;
        if runtime.reads != observed.reads {
            return Err("guest replay changed the final read ledger".into());
        }
        Ok(hashes)
    }

    fn import_database_trace(trace: &Value, profile: crate::ContractProfile) -> Result<Self> {
        profile.validate("database::db-trace", trace)?;

        let blobs = trace["blobs"].as_object().ok_or("missing blobs")?;
        let records = trace["records"].as_array().ok_or("missing records")?;
        let initial = trace["initial_db_revision"]
            .as_u64()
            .ok_or("missing initial_db_revision")?;
        let final_revision = trace["final_db_revision"]
            .as_u64()
            .ok_or("missing final_db_revision")?;
        match records.as_slice() {
            [] if initial != final_revision => {
                return Err("empty ABI 0.2 archive revisions must match".into());
            }
            [] => {}
            [first, ..] => {
                let last = records.last().ok_or("missing last database record")?;
                if first["db_before"].as_u64() != Some(initial)
                    || last["db_after"].as_u64() != Some(final_revision)
                {
                    return Err("ABI 0.2 archive revision bounds do not match records".into());
                }
            }
        }
        for record in records {
            let raw = exact_database_record_bytes(blobs, record, profile)?;
            if crate::journal::database_projection_with_profile(&raw, profile)? != *record {
                return Err("exact database record does not match archive projection".into());
            }
        }
        Self::import_archive(trace, "database::db-manifest", profile)
    }

    fn import_archive(
        trace: &Value,
        manifest_rule: &str,
        profile: crate::ContractProfile,
    ) -> Result<Self> {
        let blobs = trace["blobs"].as_object().ok_or("missing blobs")?;
        for (hash, bytes) in blobs {
            let raw =
                hex::decode(bytes.as_str().ok_or("invalid blob")?).map_err(|e| e.to_string())?;
            if hex::encode(&raw) != bytes.as_str().unwrap() {
                return Err("trace blob is not canonical hex".into());
            }
            if hash != &digest(&raw) {
                return Err("trace blob digest mismatch".into());
            }
        }
        let manifest_raw = hex::decode(
            blobs
                .get(trace["manifest_hash"].as_str().ok_or("manifest pin")?)
                .and_then(Value::as_str)
                .ok_or("missing manifest blob")?,
        )
        .map_err(|e| e.to_string())?;
        let manifest: Value = if manifest_rule == "guest-read-manifest" {
            let value = coglet_types::decode_profile(&manifest_raw)?;
            let manifest = value
                .deserialized()
                .map_err(|_| "invalid private archive manifest")?;
            guest_read::manifest(profile, &manifest)?;
            if !guest_read::selected(&manifest) {
                return Err("guest read archive requires ABI 1.2 manifest".into());
            }
            manifest
        } else {
            if profile == crate::ContractProfile::Surface01 {
                hash_upgrade::decode_current(manifest_rule, &manifest_raw)?
            } else {
                crate::profile_codec::decode(profile.rule(manifest_rule), &manifest_raw)?
            }
            .deserialized()
            .map_err(|e| e.to_string())?
        };
        if manifest["id"] != trace["coglet"] {
            return Err("trace manifest identity mismatch".into());
        }
        let mut setup = json!({"manifest":manifest,"contract_profile":profile});
        if manifest_rule == "database::db-manifest" {
            setup["initial_db_revision"] = trace["initial_db_revision"].clone();
        }
        if manifest_rule == "guest-read-manifest" {
            setup["initial_reads"] = trace["initial_reads"].clone();
        }
        for key in [
            "initial_files",
            "initial_effect_ids",
            "initial_actions",
            "initial_inbox_wakes",
            "initial_timers",
            "initial_llm_requests",
        ] {
            setup[key] = trace
                .get(key)
                .ok_or_else(|| format!("missing trace {key}"))?
                .clone();
        }
        let mut runtime = Self::from_fixture(&setup)?;
        let code = runtime
            .files
            .files()
            .get("/code/bin/step.wasm")
            .ok_or("missing trace code")?;
        if trace["code_hash"] != digest(&hex::decode(code).map_err(|e| e.to_string())?)
            || blobs.get(trace["code_hash"].as_str().ok_or("code pin")?) != Some(&json!(code))
            || trace["initial_hash"] != runtime.files.tree_hash()?
        {
            return Err("trace initial snapshot/pins mismatch".into());
        }
        runtime.retained_blobs = blobs.clone();
        runtime.trace_id = Some(trace["trace_id"].clone());
        for record in trace["records"].as_array().ok_or("missing records")? {
            // step() independently computes host returns, ledgers, boundary
            // mutations and hashes. Observed guest deltas are mount-validated;
            // they are NOT evidence an independently pinned guest produced them.
            let actual = runtime.step(record, &mut ObservedTransition(record))?;
            if actual["journal"] != *record {
                return Err("archive step mismatch".into());
            }
        }
        if !trace["trailing_boundary"].is_null() {
            let record = &trace["trailing_boundary"];
            let actual = runtime.seal_boundary_inner(
                &trace["trace_id"],
                record["logical_time"].as_u64().ok_or("boundary time")?,
                record["boundary"].as_array().ok_or("boundary changes")?,
            )?;
            if actual != *record {
                return Err("archive trailing boundary mismatch".into());
            }
        }
        if manifest_rule == "guest-read-manifest" && trace["final_reads"] != json!(runtime.reads) {
            return Err("private archive final read ledger mismatch".into());
        }
        if trace["final_hash"] != runtime.files.tree_hash()? {
            return Err("trace final hash mismatch".into());
        }
        Ok(runtime)
    }

    /// Export the complete atomic header and exact journal bytes' JSON view.
    /// The caller must authorize release of private data and bind completeness.
    /// ABI 0.2 exports require content-addressed exact record bytes (WAL or an
    /// imported archive). A JSON-only 0.2 projection stays closed.
    pub fn export_trace(&self, trace_id: &Value) -> Result<Value> {
        if guest_read::selected(&self.manifest) {
            return Err("guest read archive is private".into());
        }
        if self.unresolved_attempt.is_some() {
            return Err("unresolved attempt prevents complete export".into());
        }
        if database_version(&self.manifest["version"])
            || self
                .records
                .heads()
                .any(|r| database_version(&r["version"]))
        {
            return self.export_database_trace(trace_id);
        }
        if self
            .records
            .heads()
            .any(|r| r["version"] != self.manifest["version"])
        {
            return Err("ABI 0.2 database trace export is not implemented".into());
        }
        self.export_frozen_trace(trace_id)
    }

    fn export_database_trace(&self, trace_id: &Value) -> Result<Value> {
        if !database_version(&self.manifest["version"]) {
            return Err("ABI 0.2 archive export requires a db-manifest".into());
        }
        if self
            .records
            .heads()
            .any(|r| r["version"] != self.manifest["version"])
        {
            return Err("ABI 0.2 archive export refuses mixed ABI record versions".into());
        }
        validate("correlation-id", trace_id)?;
        if self.trace_id.as_ref().is_some_and(|id| id != trace_id) {
            return Err("trace identity changed".into());
        }
        let initial = Self::from_fixture(&self.initial_setup)?;
        let code = &initial.files.files()["/code/bin/step.wasm"];
        let code_hash = digest(&hex::decode(code).map_err(|e| e.to_string())?);
        let manifest = cbor(&initial.manifest)?;
        let manifest_hash = digest(&manifest);
        let mut blobs = self.retained_blobs.clone();
        blobs.insert(code_hash.clone(), json!(code));
        blobs.insert(manifest_hash.clone(), json!(hex::encode(manifest)));
        let mut records = Vec::new();
        // Whole records are rebuilt one at a time, never retained by the export.
        for record in self.records.whole().filter(|r| r.get("step").is_some()) {
            let record = &record;
            let raw = exact_database_record_bytes(&blobs, record, self.contract_profile).map_err(
                |_| "ABI 0.2 database trace export requires exact record bytes".to_string(),
            )?;
            let projection =
                crate::journal::database_projection_with_profile(&raw, self.contract_profile)?;
            if projection != *record {
                return Err("exact database record does not match runtime projection".into());
            }
            blobs.insert(digest(&raw), json!(hex::encode(raw)));
            records.push(projection);
        }
        let trailing = self.records.whole().next_back();
        let trailing = trailing.filter(|r| r.get("step").is_none());
        if trailing
            .as_ref()
            .is_some_and(|r| r["version"] != self.manifest["version"])
        {
            return Err("ABI 0.2 archive export refuses a 0.1 trailing boundary".into());
        }
        if let Some(record) = &trailing {
            validate("database::db-boundary-record", record)?;
        }
        let (initial_db_revision, final_db_revision) = match records.as_slice() {
            [] => {
                let revision = self
                    .db_revision
                    .ok_or("empty ABI 0.2 archive requires an observed database revision")?;
                (json!(revision), json!(revision))
            }
            [first, ..] => (
                first["db_before"].clone(),
                records.last().unwrap()["db_after"].clone(),
            ),
        };
        let mut trace = json!({"version":self.manifest["version"],"trace_id":trace_id,"coglet":self.manifest["id"],
            "initial_hash":initial.files.tree_hash()?,"code_hash":code_hash,"manifest_hash":manifest_hash,
            "final_hash":self.files.tree_hash()?,"records":records,"trailing_boundary":trailing,"blobs":blobs,
            "initial_db_revision":initial_db_revision,"final_db_revision":final_db_revision});
        for key in [
            "initial_files",
            "initial_effect_ids",
            "initial_actions",
            "initial_inbox_wakes",
            "initial_timers",
            "initial_llm_requests",
        ] {
            trace[key] = self.initial_setup[key].clone();
        }
        self.contract_profile
            .validate("database::db-trace", &trace)?;
        Ok(trace)
    }

    fn export_frozen_trace(&self, trace_id: &Value) -> Result<Value> {
        validate("correlation-id", trace_id)?;
        if self.trace_id.as_ref().is_some_and(|id| id != trace_id) {
            return Err("trace identity changed".into());
        }
        let initial = Self::from_fixture(&self.initial_setup)?;
        let code = &initial.files.files()["/code/bin/step.wasm"];
        let code_hash = digest(&hex::decode(code).map_err(|e| e.to_string())?);
        let manifest = cbor(&initial.manifest)?;
        let manifest_hash = digest(&manifest);
        let mut blobs = self.retained_blobs.clone();
        blobs.insert(code_hash.clone(), json!(code));
        blobs.insert(manifest_hash.clone(), json!(hex::encode(manifest)));
        let whole = self.records.whole();
        let records: Vec<_> = whole.filter(|r| r.get("step").is_some()).collect();
        let trailing = self.records.whole().next_back();
        let trailing = trailing.filter(|r| r.get("step").is_none());
        let mut trace = json!({"version":self.manifest["version"],"trace_id":trace_id,"coglet":self.manifest["id"],
            "initial_hash":initial.files.tree_hash()?,"code_hash":code_hash,"manifest_hash":manifest_hash,
            "final_hash":self.files.tree_hash()?,"records":records,"trailing_boundary":trailing,"blobs":blobs});
        for key in [
            "initial_files",
            "initial_effect_ids",
            "initial_actions",
            "initial_inbox_wakes",
            "initial_timers",
            "initial_llm_requests",
        ] {
            trace[key] = self.initial_setup[key].clone();
        }
        if !guest_read::selected(&self.manifest) {
            self.contract_profile.validate("trace", &trace)?;
        }
        Ok(trace)
    }

    #[cfg(feature = "native-engine")]
    fn export_private_guest_read_trace(
        &self,
        trace_id: &Value,
        initial_attempts: &guest_read::Attempts,
        final_attempts: &guest_read::Attempts,
    ) -> Result<Value> {
        if !guest_read::selected(&self.manifest) {
            return Err("segment is not ABI 1.2".into());
        }
        let mut trace = self.export_frozen_trace(trace_id)?;
        trace["contract_profile"] = json!(self.contract_profile);
        trace["initial_reads"] = self
            .initial_setup
            .get("initial_reads")
            .cloned()
            .unwrap_or_else(|| json!(guest_read::Ledger::default()));
        trace["final_reads"] = json!(self.reads);
        trace["initial_read_attempts"] = json!(initial_attempts);
        trace["final_read_attempts"] = json!(final_attempts);
        guest_read::validate_trace(self.contract_profile, &trace)?;
        Ok(trace)
    }

    /// Fork a new trace-local segment from a sealed state, carrying lifetime
    /// effects, pending work, source sequence and runtime clock unchanged. This
    /// is an in-memory candidate: a durable coordinator must atomically persist
    /// it with its router/dispatch metadata before admitting or exporting work.
    pub fn start_segment(&self, trace_id: &Value) -> Result<Self> {
        if self.unresolved_attempt.is_some() {
            return Err("unresolved attempt prevents segmentation".into());
        }
        validate("correlation-id", trace_id)?;
        if !self.sealed || self.trace_id.as_ref() == Some(trace_id) {
            return Err("new segment requires sealed predecessor and fresh trace identity".into());
        }
        let mut setup = json!({"manifest":self.manifest,"contract_profile":self.contract_profile,"initial_files":self.files.files(),
            "initial_effect_ids":self.ledger,"initial_actions":self.pending_actions.values().collect::<Vec<_>>(),
            "initial_inbox_wakes":self.inbox_wakes,"initial_timers":self.pending_timers.values().collect::<Vec<_>>(),
            "initial_llm_requests":self.pending_llm.values().collect::<Vec<_>>()});
        if !self.reads.is_empty() {
            setup["initial_reads"] = json!(self.reads);
        }
        if let Some(revision) = self.db_revision {
            setup["initial_db_revision"] = json!(revision);
        }
        let mut next = Self::from_fixture(&setup)?;
        next.trace_id = Some(trace_id.clone());
        next.retained_blobs = self.retained_blobs.clone();
        next.next_source_seq = self.next_source_seq;
        next.time = self.time;
        Ok(next)
    }

    pub fn archive_state(&self) -> Result<Value> {
        Ok(
            json!({"final_hash":self.files.tree_hash()?,"pending_actions":self.pending_actions.keys().collect::<Vec<_>>(),
            "pending_inbox_wakes":self.inbox_wakes,"pending_timers":self.pending_timers.keys().collect::<Vec<_>>(),
            "pending_llm_requests":self.pending_llm.keys().collect::<Vec<_>>() }),
        )
    }
}
