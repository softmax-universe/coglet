//! Level 0.2 — `Coglet` & `ManagedCell<A>`: manifest admission, step budgets, leaf `/code` probation, and `/data` isolation.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::actor::{
    Actor, ActorException, Alarm, AlarmKind, AlarmSeverity, CapName, CogletId, Effects, Event,
    EventPayload, ExceptionKind, ResourceName, StepContext,
};

/// Hierarchical logical address of a Coglet or composite scope (e.g. `cog://athena/vulcan/coordinators/pool`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CogAddr(pub String);

impl CogAddr {
    pub fn new(addr: impl Into<String>) -> Self {
        Self(addr.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CogAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("invalid 64-hex CodeTreeHash: {0}")]
pub struct CodeTreeHashError(pub String);

/// 64 lowercase hexadecimal characters hashing `/code` (distinct from 40-hex Git object IDs).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CodeTreeHash(pub String);

impl CodeTreeHash {
    pub fn parse(raw: impl Into<String>) -> Result<Self, CodeTreeHashError> {
        let s = raw.into();
        if Self::is_hex64(&s) {
            Ok(Self(s))
        } else {
            Err(CodeTreeHashError(s))
        }
    }

    pub fn from_bytes_sha256(bytes: &[u8]) -> Self {
        Self(hex::encode(Sha256::digest(bytes)))
    }

    pub fn is_valid(&self) -> bool {
        Self::is_hex64(&self.0)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn is_hex64(s: &str) -> bool {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }
}

impl fmt::Display for CodeTreeHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepBudgets {
    pub max_time_us: u64,
    pub max_memory_bytes: u64,
    pub max_compute_fuel: u64,
    pub max_events_per_step: u32,
}

impl Default for StepBudgets {
    fn default() -> Self {
        Self {
            max_time_us: 5_000_000,
            max_memory_bytes: 64 * 1024 * 1024,
            max_compute_fuel: 50_000_000,
            max_events_per_step: 64,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub id: CogletId,
    pub subscribes: Vec<String>,
    pub needs: Vec<CapName>,
    pub owns: Vec<ResourceName>,
    pub budgets: StepBudgets,
}

impl Manifest {
    pub fn minimal(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            subscribes: Vec::new(),
            needs: Vec::new(),
            owns: Vec::new(),
            budgets: StepBudgets::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LeafPatchAction {
    PromoteCandidate {
        expected_base: CodeTreeHash,
        code_tree: CodeTreeHash,
    },
    ConfirmProbation {
        expected_generation: u64,
    },
    RollbackToLkg {
        expected_generation: u64,
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeafPatchEnvelope {
    pub generation: u64,
    pub action: LeafPatchAction,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RevisionState {
    Stable {
        active_rev: CodeTreeHash,
    },
    Probation {
        active_rev: CodeTreeHash,
        lkg_rev: CodeTreeHash,
    },
}

impl RevisionState {
    pub fn active_rev(&self) -> &CodeTreeHash {
        match self {
            Self::Stable { active_rev } | Self::Probation { active_rev, .. } => active_rev,
        }
    }

    pub fn lkg_or_active(&self) -> &CodeTreeHash {
        match self {
            Self::Stable { active_rev } => active_rev,
            Self::Probation { lkg_rev, .. } => lkg_rev,
        }
    }

    pub fn is_probation(&self) -> bool {
        matches!(self, Self::Probation { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellException {
    pub source: CogAddr,
    pub state: RevisionState,
    pub exception: ActorException,
}

impl fmt::Display for CellException {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "cell exception at {} (state={:?}): {}",
            self.source, self.state, self.exception
        )
    }
}

impl std::error::Error for CellException {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.exception)
    }
}

/// Core Level-0 runtime unit exposing declarative `Manifest`, transactional `step()`, and manage-port `patch()`.
pub trait Coglet {
    type In;
    type Out;
    type Patch;

    fn manifest(&self) -> &Manifest;
    fn generation(&self) -> u64 {
        0
    }
    fn step(
        &mut self,
        events: &[Event<EventPayload<Self::In>>],
    ) -> Result<Effects<Self::Out>, CellException>;
    fn patch(&mut self, env: Self::Patch) -> Result<RevisionState, Alarm>;
}

/// Leaf `Coglet` hosting an `Actor` with transactional `/data`, budget checks, and Expand-Then-Contract probation.
#[derive(Clone, Debug)]
pub struct ManagedCell<A: Actor> {
    addr: CogAddr,
    manifest: Manifest,
    state: RevisionState,
    generation: u64,
    step_counter: u64,
    data: BTreeMap<String, Vec<u8>>,
    logs: Vec<String>,
    granted_capabilities: Option<BTreeSet<CapName>>,
    actor: A,
}

impl<A: Actor> ManagedCell<A> {
    pub fn new(addr: CogAddr, manifest: Manifest, initial_rev: CodeTreeHash, actor: A) -> Self {
        Self {
            addr,
            manifest,
            state: RevisionState::Stable {
                active_rev: initial_rev,
            },
            generation: 0,
            step_counter: 0,
            data: BTreeMap::new(),
            logs: Vec::new(),
            granted_capabilities: None,
            actor,
        }
    }

    pub fn with_granted_capabilities(mut self, granted: BTreeSet<CapName>) -> Self {
        self.granted_capabilities = Some(granted);
        self
    }

    pub fn addr(&self) -> &CogAddr {
        &self.addr
    }

    pub fn revision_state(&self) -> &RevisionState {
        &self.state
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn step_counter(&self) -> u64 {
        self.step_counter
    }

    pub fn actor(&self) -> &A {
        &self.actor
    }

    pub fn actor_mut(&mut self) -> &mut A {
        &mut self.actor
    }

    pub fn read_data(&self, path: &str) -> Option<&[u8]> {
        self.data.get(path).map(Vec::as_slice)
    }

    pub fn write_data_direct(&mut self, path: impl Into<String>, bytes: Vec<u8>) {
        self.data.insert(path.into(), bytes);
    }

    pub fn logs(&self) -> &[String] {
        &self.logs
    }

    pub fn force_reset_revision(&mut self, rev: CodeTreeHash) {
        self.state = RevisionState::Stable { active_rev: rev };
    }

    fn reject_patch(&self, summary: impl Into<String>) -> Alarm {
        Alarm {
            source: self.addr.clone(),
            severity: AlarmSeverity::Warning,
            kind: AlarmKind::PatchRejected,
            summary: summary.into(),
        }
    }

    fn check_step_capabilities(&self, fx: &Effects<A::Out>) -> Result<(), ActorException> {
        let declared: BTreeSet<&str> = self.manifest.needs.iter().map(String::as_str).collect();
        for read in &fx.adapter_reads {
            self.verify_single_cap(&read.capability, &declared)?;
        }
        for act in &fx.adapter_actions {
            self.verify_single_cap(&act.capability, &declared)?;
        }
        Ok(())
    }

    fn verify_single_cap(
        &self,
        cap: &str,
        declared: &BTreeSet<&str>,
    ) -> Result<(), ActorException> {
        if let Some(granted) = &self.granted_capabilities {
            if !declared.contains(cap) || !granted.contains(cap) {
                return Err(ActorException {
                    kind: ExceptionKind::AdapterContractBreach,
                    message: format!("capability `{cap}` missing from manifest or active grants"),
                    retryable: false,
                });
            }
        }
        Ok(())
    }
}

impl<A: Actor> Coglet for ManagedCell<A> {
    type In = A::In;
    type Out = A::Out;
    type Patch = LeafPatchEnvelope;

    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn generation(&self) -> u64 {
        self.generation
    }

    fn step(
        &mut self,
        events: &[Event<EventPayload<Self::In>>],
    ) -> Result<Effects<Self::Out>, CellException> {
        if events.len() > self.manifest.budgets.max_events_per_step as usize {
            return Err(CellException {
                source: self.addr.clone(),
                state: self.state.clone(),
                exception: ActorException {
                    kind: ExceptionKind::InvariantViolation,
                    message: format!(
                        "batch size {} exceeds max_events_per_step {}",
                        events.len(),
                        self.manifest.budgets.max_events_per_step
                    ),
                    retryable: true,
                },
            });
        }

        let logical_time = events.last().map(|e| e.logical_time).unwrap_or(0);
        let seed = events.first().map(|e| e.seed).unwrap_or(self.step_counter);
        let mut ctx = StepContext::new(
            self.addr.clone(),
            self.step_counter,
            logical_time,
            seed,
            self.data.clone(),
        );

        let fx = self.actor.handle(events, &mut ctx).map_err(|exception| {
            // Uncommitted `ctx.data` mutations and staged effects are discarded on exception.
            CellException {
                source: self.addr.clone(),
                state: self.state.clone(),
                exception,
            }
        })?;

        if ctx.total_data_bytes() > self.manifest.budgets.max_memory_bytes {
            return Err(CellException {
                source: self.addr.clone(),
                state: self.state.clone(),
                exception: ActorException {
                    kind: ExceptionKind::OutOfMemory,
                    message: format!(
                        "/data footprint {} exceeds max_memory_bytes {}",
                        ctx.total_data_bytes(),
                        self.manifest.budgets.max_memory_bytes
                    ),
                    retryable: false,
                },
            });
        }

        self.check_step_capabilities(&fx)
            .map_err(|exception| CellException {
                source: self.addr.clone(),
                state: self.state.clone(),
                exception,
            })?;

        // Commit `/data`, audit logs, and step counter atomically.
        self.data = ctx.into_data();
        for t in &fx.telemetry {
            if let crate::actor::Telemetry::AuditLog { message, .. } = t {
                self.logs.push(message.clone());
            }
        }
        self.step_counter = self.step_counter.saturating_add(1);
        Ok(fx)
    }

    fn patch(&mut self, env: LeafPatchEnvelope) -> Result<RevisionState, Alarm> {
        if env.generation <= self.generation {
            return Err(self.reject_patch(format!(
                "non-monotonic patch generation {} <= current {}",
                env.generation, self.generation
            )));
        }

        match env.action {
            LeafPatchAction::PromoteCandidate {
                expected_base,
                code_tree,
            } => {
                if !expected_base.is_valid() || !code_tree.is_valid() {
                    return Err(self.reject_patch("invalid 64-hex CodeTreeHash"));
                }
                match &self.state {
                    RevisionState::Stable { active_rev } if *active_rev == expected_base => {
                        self.state = RevisionState::Probation {
                            active_rev: code_tree,
                            lkg_rev: expected_base,
                        };
                        self.generation = env.generation;
                        Ok(self.state.clone())
                    }
                    RevisionState::Stable { active_rev } => Err(self.reject_patch(format!(
                        "base mismatch: expected {expected_base}, active is {active_rev}"
                    ))),
                    RevisionState::Probation { .. } => {
                        Err(self.reject_patch("cell is already in Probation"))
                    }
                }
            }
            LeafPatchAction::ConfirmProbation {
                expected_generation,
            } => {
                if expected_generation != self.generation {
                    return Err(self.reject_patch(format!(
                        "expected_generation {expected_generation} != current {}",
                        self.generation
                    )));
                }
                match &self.state {
                    RevisionState::Probation { active_rev, .. } => {
                        self.state = RevisionState::Stable {
                            active_rev: active_rev.clone(),
                        };
                        self.generation = env.generation;
                        Ok(self.state.clone())
                    }
                    RevisionState::Stable { .. } => {
                        Err(self.reject_patch("cannot confirm probation when already Stable"))
                    }
                }
            }
            LeafPatchAction::RollbackToLkg {
                expected_generation,
                ..
            } => {
                if expected_generation != self.generation {
                    return Err(self.reject_patch(format!(
                        "expected_generation {expected_generation} != current {}",
                        self.generation
                    )));
                }
                match &self.state {
                    RevisionState::Probation { lkg_rev, .. } => {
                        self.state = RevisionState::Stable {
                            active_rev: lkg_rev.clone(),
                        };
                        self.generation = env.generation;
                        Ok(self.state.clone())
                    }
                    RevisionState::Stable { .. } => {
                        Err(self.reject_patch("cannot rollback when already Stable"))
                    }
                }
            }
        }
    }
}
