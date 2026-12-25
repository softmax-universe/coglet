//! Guest attempt execution and step journal construction.

use crate::ContractProfileExt;
use super::*;

impl Runtime {
    /// Compute an attempted step. No dispatch occurs here. Integration with the
    /// durable store must commit returned state + record before external effects.
    pub fn step(&mut self, inputs: &Value, engine: &mut impl Engine) -> Result<Value> {
        self.step_logs.clear();
        if legacy_version(&self.manifest["version"]) && !hash_upgrade::historical() {
            return Err("historical runtime requires hash upgrade before guest execution".into());
        }
        if self.unresolved_attempt.is_some() {
            return Err(
                "unresolved engine attempt; authoritative outcome recovery required".into(),
            );
        }
        let mut pinned_inputs = inputs.clone();
        if let Some(metadata) = engine.metadata() {
            pinned_inputs["engine"] = metadata;
        }
        let inputs = &pinned_inputs;
        if self.sealed {
            return Err("trace is sealed; start a new segment".into());
        }
        validate("correlation-id", &inputs["trace_id"])?;
        if self
            .trace_id
            .as_ref()
            .is_some_and(|id| id != &inputs["trace_id"])
        {
            return Err("trace identity changed".into());
        }
        if inputs["coglet"] != self.manifest["id"]
            || inputs["step"] != self.step
            || inputs["previous"] != self.previous
        {
            return Err("step identity/chain mismatch".into());
        }
        let time = inputs["logical_time"]
            .as_u64()
            .ok_or("missing logical_time")?;
        if time < self.time {
            return Err("runtime clock rollback".into());
        }
        validate("budgets", &inputs["budgets"])?;
        let budgets = &inputs["budgets"];
        for key in [
            "compute",
            "memory_pages",
            "wall_time_us",
            "max_events",
            "host_bytes",
        ] {
            if budgets[key].as_u64() > self.manifest["budgets"][key].as_u64() {
                return Err("effective budget exceeds manifest".into());
            }
        }
        if budgets["compute_mode"] != self.manifest["budgets"]["compute_mode"] {
            return Err("compute mode changed".into());
        }
        let events = inputs["events"].as_array().ok_or("missing events")?;
        if events.is_empty() || events.len() as u64 > budgets["max_events"].as_u64().unwrap() {
            return Err("invalid event batch size".into());
        }
        for event in events {
            if event["kind"] == guest_read::REPLY {
                return Err("guest read replies require an inbox wake".into());
            }
            self.contract_profile.validate("event", event)?;
        }
        let before_hash = self.files.tree_hash()?;
        let (
            input,
            mut inbox_wakes,
            mut pending_llm,
            mut pending_actions,
            mut next_source_seq,
            reads,
        ) = self.stage_boundary(inputs["boundary"].as_array().ok_or("missing boundary")?)?;
        let inbox_wake_count = inbox_wakes.len();
        let inbox = crate::boundary::inbox_shared(&input, self.contract_profile)?;
        let mut pending_timers = self.pending_timers.clone();
        let mut expired_work_llm = Vec::new();
        for event in events {
            if event["source"] == inputs["coglet"] {
                next_source_seq = next_source_seq.max(
                    event["seq"]
                        .as_u64()
                        .unwrap()
                        .checked_add(1)
                        .ok_or("runtime source seq exhausted")?,
                );
            }
            if event["kind"] == "runtime.timer" {
                let id = event["payload"]["id"].as_str().ok_or("missing timer ID")?;
                let timer = pending_timers
                    .remove(id)
                    .ok_or("timer wake has no committed pending request")?;
                if event["source"] != inputs["coglet"]
                    || event["correlation_id"] != timer["id"]
                    || event["payload"] != json!({"id":timer["id"],"at":timer["at"]})
                    || timer["at"].as_u64().unwrap() > time
                    || event["logical_time"].as_u64().unwrap() > time
                {
                    return Err("timer wake mismatch or not due".into());
                }
                // Retire only the exact original ask request retained by a
                // committed assignment. Derive this in Runtime::step so reopen
                // replays the same transition, never a coordinator-only edit.
                if let Some(raw) = input.files().get(coglet_types::work_clock::PROJECTION_PATH)
                    && let Some(rows) = coglet_types::work_clock::RequestClocks::decode(
                        &hex::decode(raw).map_err(|e| e.to_string())?,
                    )
                    && let Some(row) = rows.requests.get(id)
                    && row.body["kind"] == "ask"
                    && row
                        .mapping
                        .deadline(
                            row.body["deadline"].as_u64().ok_or("Work deadline")?,
                            row.mapping.executor_after,
                        )
                        .is_some_and(|d| timer["at"] == d.local_deadline)
                {
                    for record in self.records.heads().filter(|r| {
                        r["status"] == "committed"
                            && r["timers"] == json!([timer])
                            && r["events"].as_array().is_some_and(|es| {
                                es.iter().any(|e| {
                                    e["kind"] == "intent.assign"
                                        && e["payload"] == row.body
                                        && e["correlation_id"] == row.correlation
                                })
                            })
                    }) {
                        for request in record["llm_requests"].as_array().into_iter().flatten() {
                            if request["capability"] == "llm.complete"
                                && request["correlation_id"] == row.correlation
                                && request["input"] == json!({"prompt":row.body["text"]})
                                && let Some(key) = request["id"].as_str()
                                && pending_llm.get(key) == Some(request)
                            {
                                expired_work_llm.push(key.to_owned());
                            }
                        }
                    }
                }
            }
            if event["kind"] == "runtime.inbox" {
                let index = event["payload"]["index"]
                    .as_u64()
                    .ok_or("invalid inbox wake index")?;
                if inbox_wakes.pop_front() != Some(index) {
                    return Err("inbox wake absent or out of order".into());
                }
                let message = &inbox[index as usize];
                if event["source"] != inputs["coglet"]
                    || event["payload"] != json!({"index":index,"id":message["id"]})
                    || event["correlation_id"] != message["event"]["correlation_id"]
                {
                    return Err("inbox wake mismatch".into());
                }
            }
        }
        let mut host = StepHost::new(
            input.clone(),
            self.ledger.clone(),
            inputs,
            self.contract_profile,
        );
        let read_profile = guest_read::selected(&self.manifest);
        if read_profile {
            let context =
                guest_read::Context::parse(&inputs["read_context"], &inputs["coglet"], time)?;
            // Like live admission, replay must account for every materialized
            // wake because the guest can read the entire inbox file.
            if context.sources.is_empty() && inbox_wake_count != 1 {
                return Err(
                    "empty guest read authority requires exactly one pending inbox wake".into(),
                );
            }
            if context.code_hash
                != digest(&crate::filesystem::decode_hex(
                    self.files
                        .files()
                        .get("/code/bin/step.wasm")
                        .ok_or("missing step code")?,
                )?)
                || context.manifest_hash != digest(&cbor(&self.manifest)?)
            {
                return Err("guest read context differs from execution pins".into());
            }
            host.read_context = Some(context);
            host.reads = reads.clone();
        } else if inputs.get("read_context").is_some() {
            return Err("guest read context outside ABI 1.2".into());
        }
        engine.admit(inputs, &host)?;
        self.unresolved_attempt = Some(inputs.clone());
        let mut report = engine.execute(inputs, &mut host)?;
        validate("usage", &report.usage)?;
        if report.failure.is_none() {
            for (field, kind) in [
                ("compute", "compute"),
                ("memory_pages", "memory"),
                ("wall_time_us", "wall"),
                ("host_bytes", "host_bytes"),
            ] {
                if report.usage[field].as_u64().unwrap() > budgets[field].as_u64().unwrap() {
                    report.failure = Some(json!({"kind":kind,"error":{
                        "code":if kind == "wall" { "deadline_exceeded" } else { "resource_exhausted" },
                        "message":format!("step {field} budget exhausted"),"retryable":false}}));
                    break;
                }
            }
        }
        if !database_version(&inputs["version"])
            && report.failure.is_none()
            && inbox_admission::step_host_growth(&input, &host)?
                > inbox_admission::MAX_HOST_RECORD_RESERVE
        {
            host.log_stream.clear();
            report.failure = Some(json!({
                "kind": "host_bytes",
                "error": {
                    "code": "resource_exhausted",
                    "message": "step materialized output exceeds WAL record reserve",
                    "retryable": false
                }
            }));
        }
        let committed = report.failure.is_none();
        let output = if committed {
            host.files.clone()
        } else {
            input.clone()
        };
        // A recorded ABI 0.2 record re-enters here only to be re-derived from
        // its ordinary host calls (offline/durable reconstruction).
        let recorded_database = database_version(&inputs["version"]);
        let observation = if recorded_database {
            None
        } else {
            engine.database_observation(committed)?
        };
        let raw_code_hash = || {
            Ok::<_, String>(digest(&crate::filesystem::decode_hex(
                self.files
                    .files()
                    .get("/code/bin/step.wasm")
                    .ok_or("missing /code/bin/step.wasm")?,
            )?))
        };
        #[cfg(any(feature = "native-engine", feature = "portable-engine"))]
        let code_hash = if legacy_version(&self.manifest["version"]) {
            // Historical snapshots may contain now-forbidden .git components;
            // no current filesystem mount is needed for offline reconstruction.
            raw_code_hash()?
        } else {
            self.files
                .decoded_fs()?
                .blob_hash("/code/bin/step.wasm")
                .map_err(|e| e.to_string())?
                .to_owned()
        };
        #[cfg(not(any(feature = "native-engine", feature = "portable-engine")))]
        let code_hash = raw_code_hash()?;
        let mut record = json!({
            "version":if observation.is_some() { "1.1" } else { if legacy_version(&self.manifest["version"]) { "0.1" } else { "1.0" } },
            "trace_id":inputs["trace_id"], "coglet":inputs["coglet"],
            "step":self.step,"logical_time":time,"seed":inputs["seed"],"previous":self.previous,
            "code_hash":code_hash,
            "manifest_hash":digest(&cbor(&self.manifest)?),"before_hash":before_hash,
            "input_hash":input.tree_hash()?,"output_hash":output.tree_hash()?,
            "engine":inputs["engine"],"budgets":budgets,"grants":inputs["grants"],
            "events":events,"boundary":inputs["boundary"],"calls":if observation.is_some() { vec![] } else { host.calls.clone() },"actions":if committed { host.actions.clone() } else { vec![] },
            "timers":if committed { host.timers.clone() } else { vec![] },
            "llm_requests":if committed { host.llm_requests.clone() } else { vec![] },
            "logs":if committed { host.logs.clone() } else { vec![] },
            "input_files":input.files(),"output_files":output.files(),"usage":report.usage,
            "status":if report.failure.is_some() { "aborted" } else { "committed" }
        });
        if read_profile {
            if observation.is_some() || recorded_database {
                return Err("combined database and guest read profiles are unsupported".into());
            }
            record["version"] = json!(guest_read::VERSION);
            record["read_context"] = inputs["read_context"].clone();
        }
        if let Some(failure) = report.failure {
            record["failure"] = failure;
        }
        let mut raw_record = None;
        if let Some(observation) = observation {
            // Native 0.2 record: calls stay native values; the JSON record is
            // only the projection derived from the final exact bytes.
            for (key, value) in [
                ("db_before", observation.db_before),
                ("db_after", observation.db_after),
                ("db_schema_version", observation.schema_version),
            ] {
                record[key] = json!(value);
            }
            record["db_catalog_hash"] = json!(observation.catalog_hash);
            let mut native = profile_value(&record, 0)?;
            let coglet_types::Value::Map(entries) = &mut native else {
                return Err("database record is not a map".into());
            };
            let calls = entries
                .iter_mut()
                .find(|(k, _)| matches!(k, coglet_types::Value::Text(t) if t == "calls"))
                .ok_or("missing calls")?;
            calls.1 = coglet_types::Value::Array(observation.calls);
            let hash = digest(&coglet_types::encode_profile(&coglet_types::Value::Map(
                entries.clone(),
            ))?);
            entries.push((
                coglet_types::Value::Text("record_hash".into()),
                coglet_types::Value::Text(hash),
            ));
            let raw = if self.contract_profile == crate::ContractProfile::Surface01 {
                hash_upgrade::encode_database(&native)?
            } else {
                crate::profile_codec::encode(
                    self.contract_profile.rule("database::db-step-record"),
                    &native,
                )?
            };
            record = crate::journal::database_projection_with_profile(&raw, self.contract_profile)?;
            raw_record = Some(raw);
        } else if recorded_database {
            // Host-owned state was re-derived from the recorded ordinary calls.
            // Everything derivable must agree with the (already hash-checked)
            // projection before it is adopted as this runtime's record.
            let recorded = inputs;
            let mut derived = record.clone();
            derived["version"] = inputs["version"].clone();
            for key in [
                "version",
                "trace_id",
                "coglet",
                "step",
                "logical_time",
                "seed",
                "previous",
                "code_hash",
                "manifest_hash",
                "before_hash",
                "input_hash",
                "output_hash",
                "engine",
                "budgets",
                "grants",
                "events",
                "boundary",
                "actions",
                "timers",
                "llm_requests",
                "logs",
                "input_files",
                "output_files",
                "usage",
                "status",
            ] {
                if recorded.get(key) != derived.get(key) {
                    return Err(format!(
                        "recorded database step differs from host state: {key}"
                    ));
                }
            }
            if recorded.get("failure") != derived.get("failure") {
                return Err("recorded database failure differs".into());
            }
            record = recorded.clone();
        } else {
            record["record_hash"] = Value::String(crate::cbor_digest(&record)?);
            guest_read::record(self.contract_profile, "step-record", &record)?;
        }
        let mut result = json!({"state_hash":record["output_hash"],"record_hash":record["record_hash"],"journal":record});
        if let Some(raw) = raw_record {
            result["record_raw"] = json!(hex::encode(raw));
        }
        self.previous = record["record_hash"].clone();
        self.trace_id = Some(inputs["trace_id"].clone());
        self.files = output;
        self.inbox_wakes = inbox_wakes;
        self.reads = if committed { host.reads } else { reads };
        if committed {
            for id in expired_work_llm {
                pending_llm.remove(&id);
            }
            self.step_logs = std::mem::take(&mut host.log_stream);
            self.ledger = host.ledger;
            for request in host.llm_requests {
                pending_llm.insert(request["id"].as_str().unwrap().into(), request);
            }
            for timer in host.timers {
                pending_timers.insert(timer["id"].as_str().unwrap().into(), timer);
            }
            for action in host.actions {
                // Calibrated Work completion retires only its original scheduled
                // timeout. The journal and effect-ID ledger retain the evidence.
                if action["capability"] == "intent.complete"
                    && let Some(id) = action["args"]["request"].as_str()
                    && let Some(raw) = self
                        .files
                        .files()
                        .get(coglet_types::work_clock::PROJECTION_PATH)
                    && let Some(rows) = coglet_types::work_clock::RequestClocks::decode(
                        &hex::decode(raw).map_err(|e| e.to_string())?,
                    )
                    && let Some(row) = rows.requests.get(id)
                    && row.body["kind"] == "ask"
                    && [
                        "request", "owner", "executor", "turn", "call", "epoch", "deadline",
                    ]
                    .iter()
                    .all(|k| row.body[k] == action["args"][k])
                    && action["correlation_id"] == row.correlation
                    && pending_timers
                        .get(id)
                        .is_some_and(|t| t["at"] == action["deadline"])
                {
                    pending_timers.remove(id);
                }
                pending_actions.insert(action["id"].as_str().unwrap().into(), action);
            }
        }
        self.pending_actions = pending_actions;
        self.pending_timers = pending_timers;
        self.next_source_seq = next_source_seq;
        self.pending_llm = pending_llm;
        self.time = time;
        if database_version(&record["version"]) {
            self.db_revision = Some(record["db_after"].as_u64().ok_or("missing DB revision")?);
        }
        self.step = self.step.checked_add(1).ok_or("step counter exhausted")?;
        self.records.push(record);
        self.unresolved_attempt = None;
        Ok(result)
    }
}
