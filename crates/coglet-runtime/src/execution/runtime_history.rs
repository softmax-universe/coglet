//! Runtime recovery, boundary staging, sealing, and replay.

use super::*;

impl Runtime {
    /// Validates against the records of `store` from `offset` on, one at a time.
    pub(super) fn validate_recovered(&self, store: &DurableStore, offset: usize) -> Result<()> {
        let heads = &store.record_heads()[offset..];
        self.files.validate_work_executor(&self.manifest["id"])?;
        for (hash, bytes) in &self.retained_blobs {
            let raw = hex::decode(bytes.as_str().ok_or("invalid retained blob")?)
                .map_err(|e| e.to_string())?;
            if &digest(&raw) != hash {
                return Err("retained blob digest mismatch".into());
            }
        }
        let derived = Self::reconstruct_each(
            &self.initial_setup,
            store.each_record(offset..store.record_count()),
        )?;
        if self.contract_profile != derived.contract_profile
            || self.files != derived.files
            || self
                .db_revision
                .is_some_and(|revision| Some(revision) != derived.db_revision)
            || self.manifest != derived.manifest
            || self.ledger != derived.ledger
            || self.reads != derived.reads
            || self.inbox_wakes != derived.inbox_wakes
            || self.pending_actions != derived.pending_actions
            || self.pending_llm != derived.pending_llm
            || self.pending_timers != derived.pending_timers
            || self.next_source_seq < derived.next_source_seq
        {
            return Err("recovered host state differs from journal reconstruction".into());
        }
        // Revalidate semantic host-state constraints; a valid WAL checksum does
        // not establish that decoded pending work or pins are self-consistent.
        let mut recovered = json!({"manifest":self.manifest,"contract_profile":self.contract_profile,"initial_files":self.files.files(),
            "initial_effect_ids":self.ledger,"initial_inbox_wakes":self.inbox_wakes,
            "initial_timers":self.pending_timers.values().collect::<Vec<_>>(),
            "initial_actions":self.pending_actions.values().collect::<Vec<_>>(),
            "initial_llm_requests":self.pending_llm.values().collect::<Vec<_>>() });
        if guest_read::selected(&self.manifest) {
            recovered["initial_reads"] = json!(self.reads);
        }
        Self::from_fixture(&recovered)?;
        let mut previous = Value::Null;
        let mut count = 0u64;
        let mut output_hash = None;
        let mut time = 0;
        let mut sealed = false;
        for record in heads {
            if self.trace_id.as_ref() != Some(&record["trace_id"]) {
                return Err("recovered trace identity mismatch".into());
            }
            if sealed
                || record["coglet"] != self.manifest["id"]
                || record["previous"] != previous
                || record["logical_time"].as_u64().unwrap() < time
                || output_hash
                    .as_ref()
                    .is_some_and(|hash| hash != &record["before_hash"])
            {
                return Err("recovered journal chain mismatch".into());
            }
            time = record["logical_time"].as_u64().unwrap();
            output_hash = Some(record["output_hash"].clone());
            if record.get("step").is_some() {
                if record["step"] != count {
                    return Err("recovered step counter mismatch".into());
                }
                count = count.checked_add(1).ok_or("step counter exhausted")?;
                previous = record["record_hash"].clone();
            } else {
                sealed = true;
            }
        }
        if self.step != count
            || self.previous != previous
            || self.time < time
            || self.sealed != sealed
            || output_hash.is_some_and(|hash| hash != self.files.tree_hash().unwrap_or_default())
        {
            return Err("recovered runtime/journal head mismatch".into());
        }
        Ok(())
    }

    /// Boundary-staged step inputs. An empty boundary applies nothing, so it
    /// copies only the state a step consumes instead of cloning the whole
    /// runtime (manifest, previous record, ledger, timers) first.
    pub(super) fn stage_boundary(&self, changes: &[Value]) -> Result<StagedBoundaryInputs> {
        if changes.is_empty() {
            return Ok((
                self.files.clone(),
                self.inbox_wakes.clone(),
                self.pending_llm.clone(),
                self.pending_actions.clone(),
                self.next_source_seq,
                self.reads.clone(),
            ));
        }
        let mut staged = self.clone();
        staged.apply_boundary_changes(changes)?;
        Ok((
            staged.files,
            staged.inbox_wakes,
            staged.pending_llm,
            staged.pending_actions,
            staged.next_source_seq,
            staged.reads,
        ))
    }

    // Apply only to a private candidate; callers publish it after validation and
    // persistence. This seam assumes authenticated hub/surface admission.
    pub(super) fn apply_boundary_changes(&mut self, changes: &[Value]) -> Result<()> {
        for change in changes {
            let old_count =
                crate::boundary::inbox_shared(&self.files, self.contract_profile)?.len();
            self.files = crate::boundary::apply_with_profile(
                &self.files,
                change,
                &self.manifest["id"],
                self.contract_profile,
            )?;
            let messages = crate::boundary::inbox_shared(&self.files, self.contract_profile)?;
            for message in &messages[old_count..] {
                let event = &message["event"];
                if event["source"] == self.manifest["id"] {
                    self.next_source_seq = self.next_source_seq.max(
                        event["seq"]
                            .as_u64()
                            .unwrap()
                            .checked_add(1)
                            .ok_or("runtime source seq exhausted")?,
                    );
                }
                if matches!(
                    event["kind"].as_str(),
                    Some("runtime.action_rejected" | "action.outcome")
                ) {
                    let id = event["payload"]["id"].as_str().unwrap();
                    let action = self
                        .pending_actions
                        .remove(id)
                        .ok_or("terminal message has no pending action")?;
                    if event["correlation_id"] != action["correlation_id"]
                        || event["payload"]["correlation_id"] != action["correlation_id"]
                        || (event["kind"] == "runtime.action_rejected"
                            && event["source"] != self.manifest["id"])
                        || (event["kind"] == "action.outcome"
                            && event["source"] != self.manifest["id"]
                            && !event["source"].as_str().unwrap().starts_with("surface:"))
                    {
                        return Err("terminal message correlation/source mismatch".into());
                    }
                }
                if event["kind"] == guest_read::REPLY {
                    if !guest_read::selected(&self.manifest) {
                        return Err("read reply outside ABI 1.2".into());
                    }
                    let id = event["payload"]["id"].as_str().ok_or("missing read ID")?;
                    let read = self
                        .reads
                        .pending
                        .remove(id)
                        .ok_or("read reply has no pending request")?;
                    let request = read.request()?;
                    if event["source"] != self.manifest["id"]
                        || event["correlation_id"] != request.correlation_id
                        || change["audit_id"] != message["id"]
                        || message["id"] != guest_read::inbox_identity(&self.manifest["id"], id)?
                        || (event["payload"]["ok"] == true
                            && event["logical_time"].as_u64().is_none_or(|time| {
                                time >= request.deadline.min(read.source.expires)
                            }))
                    {
                        return Err("read reply binding mismatch".into());
                    }
                }
                if event["kind"] == "llm.reply" {
                    let id = event["payload"]["request_id"].as_str().unwrap();
                    let request = self
                        .pending_llm
                        .remove(id)
                        .ok_or("LLM reply has no committed pending request")?;
                    if request["correlation_id"] != event["correlation_id"] {
                        return Err("LLM reply correlation mismatch".into());
                    }
                }
            }
            self.inbox_wakes
                .extend((old_count as u64)..(messages.len() as u64));
        }
        Ok(())
    }

    /// Seal an archive segment with durable mutations but NO guest attempt. The
    /// coordinator must commit this returned state and record before ack/export.
    pub fn seal_boundary(
        &mut self,
        trace_id: &Value,
        logical_time: u64,
        changes: &[Value],
    ) -> Result<Value> {
        if guest_read::selected(&self.manifest) {
            return Err("guest read archive is private".into());
        }
        self.seal_boundary_inner(trace_id, logical_time, changes)
    }

    pub(super) fn seal_boundary_inner(
        &mut self,
        trace_id: &Value,
        logical_time: u64,
        changes: &[Value],
    ) -> Result<Value> {
        validate("correlation-id", trace_id)?;
        if self.unresolved_attempt.is_some() {
            return Err("unresolved attempt prevents sealing".into());
        }
        if self.trace_id.as_ref().is_some_and(|id| id != trace_id) {
            return Err("trace identity changed".into());
        }
        if self.sealed || changes.is_empty() || logical_time < self.time {
            return Err("sealed/empty/nonmonotonic trailing boundary".into());
        }
        let mut next = self.clone();
        next.apply_boundary_changes(changes)?;
        let database = database_version(&self.manifest["version"]);
        let mut record = json!({"version":self.manifest["version"],"trace_id":trace_id,"coglet":self.manifest["id"],
            "previous":self.previous,"logical_time":logical_time,"boundary":changes,
            "before_hash":self.files.tree_hash()?,"output_hash":next.files.tree_hash()?,"output_files":next.files.files()});
        record["record_hash"] = json!(digest(&cbor(&record)?));
        guest_read::record(
            self.contract_profile,
            if database {
                "database::db-boundary-record"
            } else {
                "boundary-record"
            },
            &record,
        )?;
        next.sealed = true;
        next.trace_id = Some(trace_id.clone());
        next.time = logical_time;
        next.records.push(record.clone());
        *self = next;
        Ok(record)
    }

    /// Generic journal access excludes private ABI 1.2 histories.
    pub fn records(&self) -> &[Value] {
        if guest_read::selected(&self.manifest) {
            return &[];
        }
        self.records.as_slice()
    }

    /// Re-execute a journal with a pinned engine/program. Only recorded step
    /// inputs are passed to the engine, NEVER output files or recorded returns.
    /// This has no dispatch or live-provider/surface callback path.
    pub fn replay(&mut self, records: &[Value], engine: &mut impl Engine) -> Result<Vec<String>> {
        self.clone().replay_in_place(records, engine)
    }

    pub(super) fn replay_in_place(
        &mut self,
        records: &[Value],
        engine: &mut impl Engine,
    ) -> Result<Vec<String>> {
        let mut hashes = Vec::new();
        for record in records {
            let is_step = record.get("step").is_some();
            guest_read::record(
                self.contract_profile,
                if is_step {
                    "step-record"
                } else {
                    "boundary-record"
                },
                record,
            )?;
            let mut unhashed = record.clone();
            unhashed.as_object_mut().unwrap().remove("record_hash");
            if record["record_hash"] != digest(&cbor(&unhashed)?) {
                return Err("replay record checksum mismatch".into());
            }
            if is_step && record["status"] == "committed" {
                for field in ["compute", "memory_pages", "host_bytes", "wall_time_us"] {
                    if record["usage"][field].as_u64() > record["budgets"][field].as_u64() {
                        return Err("replay committed record exceeds observed budget".into());
                    }
                }
            }
            if !is_step {
                let actual = self.seal_boundary_inner(
                    &record["trace_id"],
                    record["logical_time"].as_u64().unwrap(),
                    record["boundary"].as_array().unwrap(),
                )?;
                if actual != *record {
                    return Err("replay boundary mismatch".into());
                }
                hashes.push(actual["output_hash"].as_str().unwrap().into());
                continue;
            }
            let mut inputs = serde_json::Map::new();
            for key in [
                "trace_id",
                "coglet",
                "step",
                "logical_time",
                "seed",
                "previous",
                "engine",
                "budgets",
                "grants",
                "events",
                "boundary",
            ] {
                inputs.insert(key.into(), record[key].clone());
            }
            if let Some(context) = record.get("read_context") {
                inputs.insert("read_context".into(), context.clone());
            }
            let result = self.step(&Value::Object(inputs), engine)?;
            // Wall duration is a host observation, not deterministic guest
            // state. Both executions independently enforced their wall limits.
            // Compare every other field, including deterministic usage counters,
            // effects, failure and snapshots; validate the ORIGINAL checksum
            // above and retain its identity for the next recorded chain link.
            let mut actual = result["journal"].clone();
            let mut expected = record.clone();
            for value in [&mut actual, &mut expected] {
                value.as_object_mut().unwrap().remove("record_hash");
                value["usage"]
                    .as_object_mut()
                    .unwrap()
                    .remove("wall_time_us");
            }
            if actual != expected {
                return Err(format!("replay mismatch at step {}", record["step"]));
            }
            self.previous = record["record_hash"].clone();
            hashes.push(result["state_hash"].as_str().unwrap().into());
        }
        Ok(hashes)
    }
}
