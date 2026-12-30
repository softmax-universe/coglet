//! Fixture setup and initial runtime validation.

use super::*;
use crate::ContractProfileExt;

impl Runtime {
    pub fn from_fixture(setup: &Value) -> Result<Self> {
        // Select the manifest ABI independently of the Surface wire profile.
        // The private historical reader alone can reconstruct legacy pins.
        let contract_profile = crate::ContractProfile::from_setup(setup)?;
        if guest_read::selected(&setup["manifest"]) {
            guest_read::manifest(contract_profile, &setup["manifest"])?;
            if setup.get("initial_db_revision").is_some() {
                return Err("combined database and guest read profiles are unsupported".into());
            }
        } else if contract_profile == crate::ContractProfile::Surface01 {
            if database_version(&setup["manifest"]["version"]) {
                validate("database::db-manifest", &setup["manifest"])?;
            } else {
                validate("manifest", &setup["manifest"])?;
            }
        } else {
            contract_profile.validate_manifest(&setup["manifest"])?;
        }
        let files = Snapshot::new(
            serde_json::from_value(setup["initial_files"].clone()).map_err(|e| e.to_string())?,
        )?;
        files.validate_work_executor(&setup["manifest"]["id"])?;
        let code = hex::decode(
            files
                .files()
                .get("/code/bin/step.wasm")
                .ok_or("missing step.wasm")?,
        )
        .map_err(|e| e.to_string())?;
        let provenance = hex::decode(
            files
                .files()
                .get("/code/build/provenance.cbor")
                .ok_or("missing build provenance")?,
        )
        .map_err(|e| e.to_string())?;
        let provenance = crate::profile_codec::decode_build_record(&provenance)?;
        if provenance["rewritten_sha256"] != digest(&code) {
            return Err("provenance code mismatch".into());
        }
        validate("effect-ledger", &setup["initial_effect_ids"])?;
        for kind in ["actions", "timers", "llm_requests"] {
            let ids = setup["initial_effect_ids"][kind].as_array().unwrap();
            if ids
                .windows(2)
                .any(|pair| pair[0].as_str().unwrap() >= pair[1].as_str().unwrap())
            {
                return Err("effect ledger must be sorted and duplicate-free".into());
            }
        }
        let ledger: EffectLedger = serde_json::from_value(setup["initial_effect_ids"].clone())
            .map_err(|e| e.to_string())?;
        let mut pending_llm = BTreeMap::new();
        for request in setup["initial_llm_requests"]
            .as_array()
            .ok_or("missing initial_llm_requests")?
        {
            contract_profile.validate("llm-request", request)?;
            let id = request["id"].as_str().unwrap();
            if !ledger["llm_requests"].contains(id)
                || pending_llm.insert(id.into(), request.clone()).is_some()
            {
                return Err("invalid initial LLM request ledger".into());
            }
        }
        let inbox = crate::boundary::inbox_shared(&files, contract_profile)?;
        let inbox_wakes: VecDeque<u64> =
            serde_json::from_value(setup["initial_inbox_wakes"].clone())
                .map_err(|e| e.to_string())?;
        let mut previous_index = None;
        for index in &inbox_wakes {
            if *index >= inbox.len() as u64
                || previous_index.is_some_and(|previous| previous >= *index)
            {
                return Err("invalid initial inbox wakes".into());
            }
            previous_index = Some(*index);
        }
        let mut pending_timers = BTreeMap::new();
        for timer in setup["initial_timers"]
            .as_array()
            .ok_or("missing initial_timers")?
        {
            validate("timer-request", timer)?;
            let id = timer["id"].as_str().unwrap();
            if !ledger["timers"].contains(id)
                || pending_timers.insert(id.into(), timer.clone()).is_some()
            {
                return Err("invalid initial timer ledger".into());
            }
        }
        let mut pending_actions = BTreeMap::new();
        // abi.step fixture setup predates trace headers and omits this field.
        // Trace import must require it explicitly before using this setup seam.
        let empty_actions = json!([]);
        for action in setup
            .get("initial_actions")
            .unwrap_or(&empty_actions)
            .as_array()
            .ok_or("invalid initial_actions")?
        {
            contract_profile.validate("action", action)?;
            let id = action["id"].as_str().unwrap();
            if action["coglet"] != setup["manifest"]["id"]
                || !ledger["actions"].contains(id)
                || pending_actions.insert(id.into(), action.clone()).is_some()
                || inbox.iter().any(|message| {
                    matches!(
                        message["event"]["kind"].as_str(),
                        Some("action.outcome" | "runtime.action_rejected")
                    ) && message["event"]["payload"]["id"] == id
                })
            {
                return Err("invalid initial pending action ledger".into());
            }
        }
        let db_revision = setup
            .get("initial_db_revision")
            .map(|value| value.as_u64().ok_or("invalid initial database revision"))
            .transpose()?;
        let reads: guest_read::Ledger = if let Some(state) = setup.get("initial_reads") {
            if !guest_read::selected(&setup["manifest"]) {
                return Err("guest read ledger requires ABI 1.2".into());
            }
            serde_json::from_value(state.clone()).map_err(|_| "invalid initial read ledger")?
        } else {
            Default::default()
        };
        let owner = &setup["manifest"]["id"];
        reads.validate(owner)?;
        for message in inbox
            .iter()
            .filter(|message| message["event"]["kind"] == guest_read::REPLY)
        {
            let event = &message["event"];
            let id = event["payload"]["id"]
                .as_str()
                .ok_or("missing initial read ID")?;
            if !guest_read::selected(&setup["manifest"])
                || event["source"] != *owner
                || message["id"] != guest_read::inbox_identity(owner, id)?
                || !reads.ids.contains(id)
                || reads.pending.contains_key(id)
            {
                return Err("invalid initial guest read terminal or tombstone".into());
            }
        }
        let mut runtime = Self {
            contract_profile,
            db_revision,
            initial_setup: json!({"manifest":setup["manifest"],"initial_files":setup["initial_files"],
                "initial_effect_ids":setup["initial_effect_ids"],"initial_actions":setup.get("initial_actions").unwrap_or(&empty_actions),
                "initial_inbox_wakes":setup["initial_inbox_wakes"],"initial_timers":setup["initial_timers"],
                "initial_llm_requests":setup["initial_llm_requests"]}).into(),
            retained_blobs: serde_json::Map::new(),
            files,
            manifest: setup["manifest"].clone(),
            step: 0,
            time: 0,
            previous: Value::Null,
            records: Default::default(),
            ledger,
            reads,
            inbox_wakes,
            pending_llm,
            pending_timers,
            pending_actions,
            unresolved_attempt: None,
            next_source_seq: 0,
            sealed: false,
            trace_id: None,
            step_logs: Vec::new(),
        };
        if !runtime.reads.is_empty() {
            std::sync::Arc::make_mut(&mut runtime.initial_setup)["initial_reads"] =
                json!(runtime.reads);
        }
        if let Some(revision) = db_revision {
            std::sync::Arc::make_mut(&mut runtime.initial_setup)["initial_db_revision"] =
                json!(revision);
        }
        // Keep normalized setup bytes unchanged for legacy/default callers.
        if contract_profile != crate::ContractProfile::Surface01 {
            std::sync::Arc::make_mut(&mut runtime.initial_setup)["contract_profile"] =
                serde_json::to_value(contract_profile).map_err(|e| e.to_string())?;
        }
        Ok(runtime)
    }
}
