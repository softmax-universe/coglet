//! Offline native execution only: validate and replay the baseline archive, then
//! re-execute recorded *inputs* with a fresh candidate runtime. Never inject
//! recorded host returns/output files or dispatch effects to the live world.
use crate::gate::prediction::{TryPrediction, TryResult, score_live_try};
use crate::gate::statements::{Reading, Rule, StatementScorecard, TraceStep, score_statements};
use crate::gate::{GateFailure, hash_value, wasm_hash};
use coglet_runtime::{NativeEngine, Runtime, cbor};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Episode {
    /// Complete, already-authorized coglet-trace Store::fetch archive.
    pub archive: Value,
    /// Conservative declared input dependencies. All are checked on every step.
    /// Pointer root is {events,actions,timers,llm_requests,files}, not a world API.
    pub readings: Vec<Reading>,
    pub expected: Vec<Rule>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EpisodeScore {
    pub steps: usize,
    pub statements: StatementScorecard,
    pub prediction: TryResult,
    pub failures: Vec<GateFailure>,
    pub compute: Vec<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RehearsalScorecard {
    pub episodes: Vec<EpisodeScore>,
    pub failures: Vec<GateFailure>,
}
impl RehearsalScorecard {
    pub fn passed(&self) -> bool {
        !self.episodes.is_empty()
            && self.failures.is_empty()
            && self.episodes.iter().all(|e| e.failures.is_empty())
    }
}
/// Only the real rehearsal path can construct evidence. Deliberately NOT
/// Deserialize: an untrusted candidate cannot upload a self-authored pass flag.
#[derive(Debug)]
pub struct RehearsalEvidence {
    pub(crate) candidate_hash: String,
    pub(crate) prediction_hash: String,
    pub(crate) corpus_hash: String,
    pub(crate) scorecard: RehearsalScorecard,
}
impl RehearsalEvidence {
    pub fn scorecard(&self) -> &RehearsalScorecard {
        &self.scorecard
    }
}
fn setup(archive: &Value) -> Result<Value, String> {
    let blobs = archive["blobs"].as_object().ok_or("missing blobs")?;
    let key = archive["manifest_hash"]
        .as_str()
        .ok_or("missing manifest hash")?;
    let bytes = hex::decode(
        blobs
            .get(key)
            .and_then(Value::as_str)
            .ok_or("missing manifest blob")?,
    )
    .map_err(|e| e.to_string())?;
    let manifest: Value = coglet_types::decode("manifest", &bytes)?
        .deserialized()
        .map_err(|e| e.to_string())?;
    let mut value = json!({"manifest":manifest});
    for key in [
        "initial_files",
        "initial_effect_ids",
        "initial_actions",
        "initial_inbox_wakes",
        "initial_timers",
        "initial_llm_requests",
    ] {
        value[key] = archive[key].clone();
    }
    Ok(value)
}
fn engine(code: Vec<u8>, setup: &Value) -> Result<NativeEngine, String> {
    NativeEngine::new(code, &setup["manifest"]["budgets"], 8_388_608, 65_536)
}
fn observation(journal: &Value) -> Value {
    json!({"events":journal["events"], "actions":journal["actions"], "timers":journal["timers"],
        "llm_requests":journal["llm_requests"], "files":journal["output_files"]})
}
fn data_files(journal: &Value) -> Value {
    Value::Object(
        journal["output_files"]
            .as_object()
            .unwrap()
            .iter()
            .filter(|(p, _)| !p.starts_with("/code/"))
            .map(|(p, v)| (p.clone(), v.clone()))
            .collect(),
    )
}
fn run_episode(
    wasm: &[u8],
    prediction: &TryPrediction,
    episode: &Episode,
) -> Result<EpisodeScore, String> {
    Runtime::import_trace(&episode.archive)?;
    for reading in &episode.readings {
        reading.validate()?;
    }
    for rule in &episode.expected {
        rule.validate()?;
    }
    let mut s = setup(&episode.archive)?;
    let original = hex::decode(
        s["initial_files"]["/code/bin/step.wasm"]
            .as_str()
            .ok_or("missing code")?,
    )
    .map_err(|e| e.to_string())?;
    let records = episode.archive["records"]
        .as_array()
        .ok_or("missing records")?;
    if records.is_empty() {
        return Err("empty rehearsal episode".into());
    }
    let mut baseline_records = records.clone();
    if !episode.archive["trailing_boundary"].is_null() {
        baseline_records.push(episode.archive["trailing_boundary"].clone());
    }
    Runtime::from_fixture(&s)?.replay(&baseline_records, &mut engine(original, &s)?)?;
    // Replay-only code overlay. This is NOT a build attestation: the engine still
    // independently validates the candidate. Never export this synthetic provenance.
    let raw = hex::decode(
        s["initial_files"]["/code/build/provenance.cbor"]
            .as_str()
            .ok_or("missing provenance")?,
    )
    .map_err(|e| e.to_string())?;
    let mut provenance: Value = coglet_types::decode_profile(&raw)?
        .deserialized()
        .map_err(|e| e.to_string())?;
    provenance["rewritten_sha256"] = json!(wasm_hash(wasm));
    s["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(wasm));
    s["initial_files"]["/code/build/provenance.cbor"] = json!(hex::encode(cbor(&provenance)?));
    let mut runtime = Runtime::from_fixture(&s)?;
    let mut candidate = engine(wasm.to_vec(), &s)?;
    let mut failures = vec![];
    let mut trace = vec![];
    let mut compute = vec![];
    for record in records {
        let mut inputs = json!({});
        for k in [
            "trace_id",
            "coglet",
            "step",
            "logical_time",
            "seed",
            "engine",
            "budgets",
            "grants",
            "events",
            "boundary",
        ] {
            inputs[k] = record[k].clone();
        }
        inputs["previous"] = runtime
            .records()
            .last()
            .map(|r| r["record_hash"].clone())
            .unwrap_or(Value::Null);
        let actual = runtime.step(&inputs, &mut candidate)?;
        let journal = &actual["journal"];
        let step = record["step"].as_u64().ok_or("missing step")?;
        if journal["status"] != "committed" {
            failures.push(GateFailure::GuestFailure {
                step,
                detail: journal["failure"].to_string(),
            });
        }
        let used = journal["usage"]["compute"]
            .as_u64()
            .ok_or("missing compute usage")?;
        let baseline = record["usage"]["compute"]
            .as_u64()
            .ok_or("missing baseline compute")?;
        compute.push(used);
        if used > baseline {
            failures.push(GateFailure::ComputeRegression {
                step,
                baseline,
                candidate: used,
            });
        }
        // Recorded trajectories are valid only up to the first different move.
        // Conservatively reject any effect or non-code filesystem difference.
        if ["actions", "timers", "llm_requests"]
            .iter()
            .any(|k| journal[*k] != record[*k])
            || data_files(journal) != data_files(record)
        {
            failures.push(GateFailure::ExpectedResultMismatch { step });
        }
        let observed = observation(journal);
        for reading in episode.readings.iter().chain(
            episode
                .expected
                .iter()
                .chain(&prediction.expect)
                .flat_map(|rule| {
                    rule.when
                        .iter()
                        .chain(&rule.expect)
                        .map(|p| &p.reading)
                        .chain(&rule.unless_changed)
                }),
        ) {
            if reading.read(&observed).is_none() {
                failures.push(GateFailure::MissingReading {
                    step,
                    pointer: reading.pointer.clone(),
                });
            }
        }
        trace.push(TraceStep {
            episode: episode.archive["trace_id"]
                .as_str()
                .ok_or("missing trace id")?
                .into(),
            step,
            policy_version: prediction.policy_version.clone(),
            observation: observed,
        });
    }
    let statements = score_statements(&episode.expected, &trace);
    if !episode.expected.is_empty() && !statements.passed() {
        failures.push(GateFailure::StatementMismatch);
    }
    let result = score_live_try(prediction, &trace);
    if !matches!(result, TryResult::Passed(_)) {
        failures.push(GateFailure::PredictionMismatch);
    }
    Ok(EpisodeScore {
        steps: trace.len(),
        statements,
        prediction: result,
        failures,
        compute,
    })
}
pub(crate) fn rehearse(
    wasm: &[u8],
    prediction: &TryPrediction,
    corpus: &[Episode],
) -> Result<RehearsalEvidence, String> {
    prediction.validate()?;
    let mut card = RehearsalScorecard {
        episodes: vec![],
        failures: vec![],
    };
    if corpus.is_empty() {
        card.failures.push(GateFailure::EmptyCorpus);
    }
    for episode in corpus {
        match run_episode(wasm, prediction, episode) {
            Ok(score) => card.episodes.push(score),
            Err(detail) => card.failures.push(GateFailure::ReplayFailure(detail)),
        }
    }
    Ok(RehearsalEvidence {
        candidate_hash: wasm_hash(wasm),
        prediction_hash: hash_value(prediction)?,
        corpus_hash: hash_value(corpus)?,
        scorecard: card,
    })
}
