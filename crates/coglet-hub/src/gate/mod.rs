//! Mandatory local prediction + offline native rehearsal gate. No promotion,
//! live state mutation, LLM/provider or network interfaces.
pub mod prediction;
pub mod rehearsal;
pub use coglet_common::sqlite;
pub mod statements;
use prediction::TryPrediction;
use rehearsal::{Episode, RehearsalEvidence};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(crate) fn wasm_hash(wasm: &[u8]) -> String {
    hex::encode(Sha256::digest(wasm))
}
pub(crate) fn hash_value<T: Serialize + ?Sized>(value: &T) -> Result<String, String> {
    // Deterministic profile CBOR, including sorted map keys and no floats.
    Ok(wasm_hash(&coglet_runtime::cbor(
        &serde_json::to_value(value).map_err(|e| e.to_string())?,
    )?))
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GateFailure {
    MissingPrediction,
    InvalidPrediction(String),
    MissingRehearsal,
    RehearsalBindingMismatch,
    EmptyCorpus,
    ReplayFailure(String),
    GuestFailure {
        step: u64,
        detail: String,
    },
    ComputeRegression {
        step: u64,
        baseline: u64,
        candidate: u64,
    },
    ExpectedResultMismatch {
        step: u64,
    },
    MissingReading {
        step: u64,
        pointer: String,
    },
    StatementMismatch,
    PredictionMismatch,
    /// Native rehearsal trapped a filesystem observation outside declared paths.
    UndeclaredRead {
        step: u64,
        detail: String,
    },
    /// A declared counterfactual world did not satisfy its expectations.
    CounterfactualMismatch {
        id: String,
    },
}
/// Local, typed evidence only; NOT a signed deployment/build authority envelope.
/// All fields are read-only; construction stays inside this gate.
#[derive(Debug)]
pub struct Attestation {
    candidate: String,
    prediction: String,
    corpus: String,
    scorecard: String,
}
impl Attestation {
    pub fn candidate_hash(&self) -> &str {
        &self.candidate
    }
    pub fn prediction_hash(&self) -> &str {
        &self.prediction
    }
    pub fn corpus_hash(&self) -> &str {
        &self.corpus
    }
    pub fn scorecard_hash(&self) -> &str {
        &self.scorecard
    }
}
#[derive(Debug)]
pub enum GateVerdict {
    Approved(Attestation),
    Rejected(Vec<GateFailure>),
}
pub struct Candidate<'a> {
    pub wasm: &'a [u8],
    pub prediction: Option<&'a TryPrediction>,
    pub rehearsal: Option<&'a RehearsalEvidence>,
}
/// Construct only from operator-selected, authorized corpus archives. A caller
/// that chooses an unrepresentative corpus has not qualified a production policy.
pub struct Gate {
    corpus: Vec<Episode>,
    corpus_hash: String,
}
impl Gate {
    /// Identity of the operator-selected corpus, not permission to retrieve it.
    pub fn corpus_hash(&self) -> &str {
        &self.corpus_hash
    }
    pub fn new(corpus: Vec<Episode>) -> Result<Self, String> {
        let corpus_hash = hash_value(&corpus)?;
        Ok(Self {
            corpus,
            corpus_hash,
        })
    }
    pub fn rehearse(
        &self,
        wasm: &[u8],
        prediction: &TryPrediction,
    ) -> Result<RehearsalEvidence, String> {
        rehearsal::rehearse(wasm, prediction, &self.corpus)
    }
    pub fn admit_candidate(&self, candidate: Candidate<'_>) -> GateVerdict {
        let mut failures = vec![];
        match candidate.prediction {
            None => failures.push(GateFailure::MissingPrediction),
            Some(p) => {
                if let Err(e) = p.validate() {
                    failures.push(GateFailure::InvalidPrediction(e));
                }
            }
        }
        if candidate.rehearsal.is_none() {
            failures.push(GateFailure::MissingRehearsal);
        }
        if !failures.is_empty() {
            return GateVerdict::Rejected(failures);
        }
        let p = candidate.prediction.unwrap();
        let evidence = candidate.rehearsal.unwrap();
        let prediction_hash = match hash_value(p) {
            Ok(h) => h,
            Err(e) => return GateVerdict::Rejected(vec![GateFailure::InvalidPrediction(e)]),
        };
        if evidence.candidate_hash != wasm_hash(candidate.wasm)
            || evidence.prediction_hash != prediction_hash
            || evidence.corpus_hash != self.corpus_hash
        {
            return GateVerdict::Rejected(vec![GateFailure::RehearsalBindingMismatch]);
        }
        if !evidence.scorecard.passed() {
            failures.extend(evidence.scorecard.failures.clone());
            for episode in &evidence.scorecard.episodes {
                failures.extend(episode.failures.clone());
            }
            return GateVerdict::Rejected(failures);
        }
        match hash_value(&evidence.scorecard) {
            Ok(scorecard) => GateVerdict::Approved(Attestation {
                candidate: evidence.candidate_hash.clone(),
                prediction: prediction_hash,
                corpus: self.corpus_hash.clone(),
                scorecard,
            }),
            Err(e) => GateVerdict::Rejected(vec![GateFailure::ReplayFailure(e)]),
        }
    }
}
