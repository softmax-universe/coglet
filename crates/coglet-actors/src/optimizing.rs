//! Level 4.3 — `SelfOptimizing<G, Grad>`: exception- & alarm-safe multi-coglet optimizer,
//! fast internal `MemoryWrite` routing, `FactoryAdapter`-gated `CoWForkable`-only `CanaryCohort`,
//! and coupled `RollbackGroupToLkg` on `Err(CellException)` or `AlarmKind::ProbationException`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::actor::{Alarm, AlarmKind, AlarmSeverity, CogAddr, Effects, Event, EventPayload};
use crate::cell::{CellException, Coglet, Manifest, RevisionState};
use crate::economics::{CalibrationDelta, CohortCreditRecord, CohortId, CohortTag};
use crate::group::{CogletGroup, GroupIn, GroupPatchEnvelope};
use crate::memory::MemoryWrite;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactoryGateReport {
    pub candidate_id: String,
    pub build_passed: bool,
    pub journal_replay_passed: bool,
    pub cache_hit_preserved: bool,
}

impl FactoryGateReport {
    pub fn is_admissible(&self) -> bool {
        self.build_passed && self.journal_replay_passed && self.cache_hit_preserved
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum SelfOptPatch<P> {
    TargetPatch(P),
    ConfigureTrial {
        min_canary_cohorts: u32,
        min_relative_gain: f64,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum OptIn<GIn, Grad = ()> {
    Domain {
        variant: Option<CohortTag>,
        msg: GIn,
    },
    Broadcast(GIn),
    FastMemoryLesson(MemoryWrite),
    Credit(CohortCreditRecord),
    Calibration(CalibrationDelta),
    ProposeGraduation(Grad),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum OptOut<GOut, Grad = ()> {
    Domain { variant_tag: CohortTag, out: GOut },
    Graduate(Grad),
}

struct CanaryTrial<G: Coglet, Grad> {
    candidate_gen: u64,
    canary: G,
    pending_patch_for_target: Option<G::Patch>,
    graduation: Option<Grad>,
}

/// Level-4 exception-safe optimizer wrapping a `Coglet` (such as `CogletGroup`) and a `CoWForkable` canary trial.
pub struct SelfOptimizing<G: Coglet, Grad = ()> {
    addr: CogAddr,
    target: G,
    target_state: RevisionState,
    lkg_gen: u64,
    probation_gen: Option<u64>,
    pending_graduation: Option<Grad>,
    canary_trial: Option<CanaryTrial<G, Grad>>,
    min_canary_cohorts: u32,
    min_relative_gain: f64,
    lkg_credits: BTreeMap<CohortId, (u32, f64)>,
    canary_credits: BTreeMap<CohortId, (u32, f64)>,
    calibrations: Vec<CalibrationDelta>,
    fast_memory_hook: Option<Box<dyn Fn(MemoryWrite) -> G::In + Send + Sync>>,
    rollback_builder: Option<Box<dyn Fn(u64, String) -> G::Patch + Send + Sync>>,
    confirm_builder: Option<Box<dyn Fn(u64) -> G::Patch + Send + Sync>>,
    drain_hook: Option<Box<dyn Fn(&mut G) -> Vec<G::Out> + Send + Sync>>,
}

impl<G: Coglet, Grad> SelfOptimizing<G, Grad> {
    pub fn new(addr: CogAddr, target: G, initial_state: RevisionState) -> Self {
        let init_gen = target.generation();
        let probation_gen = if initial_state.is_probation() {
            Some(init_gen)
        } else {
            None
        };
        Self {
            addr,
            target,
            target_state: initial_state,
            lkg_gen: init_gen,
            probation_gen,
            pending_graduation: None,
            canary_trial: None,
            min_canary_cohorts: 2,
            min_relative_gain: 0.05,
            lkg_credits: BTreeMap::new(),
            canary_credits: BTreeMap::new(),
            calibrations: Vec::new(),
            fast_memory_hook: None,
            rollback_builder: None,
            confirm_builder: None,
            drain_hook: None,
        }
    }

    pub fn with_fast_memory_hook(
        mut self,
        hook: impl Fn(MemoryWrite) -> G::In + Send + Sync + 'static,
    ) -> Self {
        self.fast_memory_hook = Some(Box::new(hook));
        self
    }

    pub fn with_lifecycle_patches(
        mut self,
        rollback: impl Fn(u64, String) -> G::Patch + Send + Sync + 'static,
        confirm: impl Fn(u64) -> G::Patch + Send + Sync + 'static,
        drain: impl Fn(&mut G) -> Vec<G::Out> + Send + Sync + 'static,
    ) -> Self {
        self.rollback_builder = Some(Box::new(rollback));
        self.confirm_builder = Some(Box::new(confirm));
        self.drain_hook = Some(Box::new(drain));
        self
    }

    pub fn target(&self) -> &G {
        &self.target
    }

    pub fn target_mut(&mut self) -> &mut G {
        &mut self.target
    }

    pub fn canary(&self) -> Option<&G> {
        self.canary_trial.as_ref().map(|t| &t.canary)
    }

    pub fn has_active_canary(&self) -> bool {
        self.canary_trial.is_some()
    }

    pub fn target_revision_state(&self) -> &RevisionState {
        &self.target_state
    }

    pub fn calibrations(&self) -> &[CalibrationDelta] {
        &self.calibrations
    }

    fn execute_coupled_rollback(&mut self, reason: String, fx: &mut Effects<OptOut<G::Out, Grad>>) {
        let prob_gen = self
            .probation_gen
            .unwrap_or_else(|| self.target.generation());
        self.pending_graduation = None;
        if let Some(build_rb) = &self.rollback_builder {
            let patch = build_rb(prob_gen, reason.clone());
            if let Ok(new_state) = self.target.patch(patch) {
                self.target_state = new_state;
                self.probation_gen = None;
                self.lkg_gen = self.target.generation();
            }
        }
        if let Some(drain) = &self.drain_hook {
            for out in drain(&mut self.target) {
                fx.outputs.push(OptOut::Domain {
                    variant_tag: CohortTag::Lkg(self.lkg_gen),
                    out,
                });
            }
        }
        fx.alarms.push(Alarm {
            source: self.addr.clone(),
            severity: AlarmSeverity::Critical,
            kind: AlarmKind::ProbationException,
            summary: format!("coupled RollbackGroupToLkg executed: {reason}"),
        });
    }

    fn record_credit(&mut self, rec: CohortCreditRecord, fx: &mut Effects<OptOut<G::Out, Grad>>) {
        let Some(vpm) = rec.group_value_per_mtok else {
            return;
        };
        match rec.variant_tag {
            CohortTag::Lkg(_) => {
                let accept = self
                    .lkg_credits
                    .get(&rec.cohort_id)
                    .map(|(seq, _)| rec.credit_seq > *seq)
                    .unwrap_or(true);
                if accept {
                    self.lkg_credits
                        .insert(rec.cohort_id.clone(), (rec.credit_seq, vpm));
                }
                // Confirm probation after a clean positive LKG/Probation credit settles.
                if let Some(prob_gen) = self.probation_gen {
                    if vpm > 0.0 {
                        if let Some(confirm) = &self.confirm_builder {
                            if let Ok(st) = self.target.patch(confirm(prob_gen)) {
                                self.target_state = st;
                                self.probation_gen = None;
                                self.lkg_gen = self.target.generation();
                                if let Some(grad) = self.pending_graduation.take() {
                                    fx.outputs.push(OptOut::Graduate(grad));
                                }
                            }
                        }
                    }
                }
            }
            CohortTag::Canary(cgen) => {
                if self.canary_trial.as_ref().map(|t| t.candidate_gen) != Some(cgen) {
                    return;
                }
                let accept = self
                    .canary_credits
                    .get(&rec.cohort_id)
                    .map(|(seq, _)| rec.credit_seq > *seq)
                    .unwrap_or(true);
                if accept {
                    self.canary_credits
                        .insert(rec.cohort_id, (rec.credit_seq, vpm));
                }
                self.evaluate_canary_cutover();
            }
        }
    }

    fn evaluate_canary_cutover(&mut self) {
        if self.canary_credits.len() < self.min_canary_cohorts as usize {
            return;
        }
        let canary_mean = self.canary_credits.values().map(|(_, v)| *v).sum::<f64>()
            / (self.canary_credits.len() as f64);
        let lkg_mean = if self.lkg_credits.is_empty() {
            0.0
        } else {
            self.lkg_credits.values().map(|(_, v)| *v).sum::<f64>()
                / (self.lkg_credits.len() as f64)
        };
        let threshold = if lkg_mean > 0.0 {
            lkg_mean * (1.0 + self.min_relative_gain)
        } else {
            lkg_mean + self.min_relative_gain
        };

        // Discard CoW trial scratch either way; promote target into Probation iff canary won.
        let Some(trial) = self.canary_trial.take() else {
            return;
        };
        self.canary_credits.clear();
        if canary_mean >= threshold {
            if let Some(patch) = trial.pending_patch_for_target {
                if let Ok(st) = self.target.patch(patch) {
                    self.probation_gen = Some(self.target.generation());
                    self.target_state = st;
                    self.pending_graduation = trial.graduation;
                }
            }
        }
    }
}

impl<MIn: Clone + 'static, MOut: 'static, Grad> SelfOptimizing<CogletGroup<MIn, MOut>, Grad> {
    /// Pre-wired constructor for `SelfOptimizing<CogletGroup<MIn, MOut>, Grad>`.
    pub fn for_group(
        addr: CogAddr,
        group: CogletGroup<MIn, MOut>,
        fast_memory_mapper: impl Fn(MemoryWrite) -> MIn + Send + Sync + 'static,
    ) -> Self {
        let init_state = group.revision_state().clone();
        Self::new(addr, group, init_state)
            .with_fast_memory_hook(move |write| GroupIn::Targeted {
                member_id: "memory".into(),
                slot_id: None,
                msg: fast_memory_mapper(write),
            })
            .with_lifecycle_patches(
                |expected_generation, reason| GroupPatchEnvelope::RollbackGroupToLkg {
                    expected_generation,
                    reason,
                },
                |expected_generation| GroupPatchEnvelope::ConfirmGroupProbation {
                    expected_generation,
                },
                |grp| grp.drain_pending_outputs(),
            )
    }

    /// Launches a `FactoryAdapter`-gated `CanaryCohort` forking ONLY `ForkPolicy::CoWForkable` members.
    pub fn start_group_canary(
        &mut self,
        candidate_gen: u64,
        candidate_patch: GroupPatchEnvelope,
        gate_report: &FactoryGateReport,
        graduation: Option<Grad>,
    ) -> Result<(), Alarm> {
        if !gate_report.is_admissible() {
            return Err(Alarm {
                source: self.addr.clone(),
                severity: AlarmSeverity::Warning,
                kind: AlarmKind::PatchRejected,
                summary: format!(
                    "FactoryGateReport `{}` failed build/replay/cache gate",
                    gate_report.candidate_id
                ),
            });
        }
        let mut forked = self.target.fork_cow_canary();
        forked.patch(candidate_patch.clone())?;
        if forked.generation() != candidate_gen {
            return Err(Alarm {
                source: self.addr.clone(),
                severity: AlarmSeverity::Warning,
                kind: AlarmKind::PatchRejected,
                summary: format!(
                    "candidate_gen {candidate_gen} != patched group generation {}",
                    forked.generation()
                ),
            });
        }
        self.canary_credits.clear();
        self.canary_trial = Some(CanaryTrial {
            candidate_gen,
            canary: forked,
            pending_patch_for_target: Some(candidate_patch),
            graduation,
        });
        Ok(())
    }
}

impl<G, Grad> Coglet for SelfOptimizing<G, Grad>
where
    G: Coglet,
    G::In: Clone,
    Grad: Clone,
{
    type In = OptIn<G::In, Grad>;
    type Out = OptOut<G::Out, Grad>;
    type Patch = SelfOptPatch<G::Patch>;

    fn manifest(&self) -> &Manifest {
        self.target.manifest()
    }

    fn generation(&self) -> u64 {
        self.target.generation()
    }

    fn step(
        &mut self,
        events: &[Event<EventPayload<Self::In>>],
    ) -> Result<Effects<Self::Out>, CellException> {
        let mut fx = Effects::new();
        let mut target_events = Vec::new();
        let mut canary_events = Vec::new();

        for ev in events {
            let EventPayload::Msg(msg) = &ev.payload else {
                continue;
            };
            match msg {
                OptIn::Domain {
                    variant,
                    msg: inner,
                } => {
                    let wrapped = Event {
                        event_id: ev.event_id.clone(),
                        step: ev.step,
                        logical_time: ev.logical_time,
                        seed: ev.seed,
                        sender: ev.sender.clone(),
                        payload: EventPayload::Msg(inner.clone()),
                    };
                    match variant {
                        Some(CohortTag::Canary(_)) if self.canary_trial.is_some() => {
                            canary_events.push(wrapped);
                        }
                        _ => target_events.push(wrapped),
                    }
                }
                OptIn::Broadcast(inner) => {
                    let wrapped = Event {
                        event_id: ev.event_id.clone(),
                        step: ev.step,
                        logical_time: ev.logical_time,
                        seed: ev.seed,
                        sender: ev.sender.clone(),
                        payload: EventPayload::Msg(inner.clone()),
                    };
                    target_events.push(wrapped.clone());
                    if self.canary_trial.is_some() {
                        canary_events.push(wrapped);
                    }
                }
                OptIn::FastMemoryLesson(write) => {
                    if let Some(hook) = &self.fast_memory_hook {
                        let mapped = hook(write.clone());
                        target_events.push(Event {
                            event_id: ev.event_id.clone(),
                            step: ev.step,
                            logical_time: ev.logical_time,
                            seed: ev.seed,
                            sender: ev.sender.clone(),
                            payload: EventPayload::Msg(mapped),
                        });
                    }
                }
                OptIn::Credit(credit) => self.record_credit(credit.clone(), &mut fx),
                OptIn::Calibration(cal) => self.calibrations.push(cal.clone()),
                OptIn::ProposeGraduation(grad) => fx.outputs.push(OptOut::Graduate(grad.clone())),
            }
        }

        if !target_events.is_empty() {
            match self.target.step(&target_events) {
                Ok(target_fx) => {
                    let has_prob_alarm = target_fx
                        .alarms
                        .iter()
                        .any(|a| matches!(a.kind, AlarmKind::ProbationException));
                    let tag = CohortTag::Lkg(self.probation_gen.unwrap_or(self.lkg_gen));
                    for out in fx.absorb_side_effects(target_fx) {
                        fx.outputs.push(OptOut::Domain {
                            variant_tag: tag.clone(),
                            out,
                        });
                    }
                    if has_prob_alarm && self.probation_gen.is_some() {
                        self.execute_coupled_rollback(
                            "AlarmKind::ProbationException raised during target step".into(),
                            &mut fx,
                        );
                    }
                }
                Err(exc) => {
                    if self.probation_gen.is_some() || exc.state.is_probation() {
                        self.execute_coupled_rollback(
                            format!("CellException during target Probation: {}", exc.exception),
                            &mut fx,
                        );
                    } else {
                        return Err(exc);
                    }
                }
            }
        }

        if !canary_events.is_empty() {
            let mut abort_canary = false;
            if let Some(trial) = &mut self.canary_trial {
                let cgen = trial.candidate_gen;
                match trial.canary.step(&canary_events) {
                    Ok(canary_fx) => {
                        if canary_fx
                            .alarms
                            .iter()
                            .any(|a| matches!(a.kind, AlarmKind::ProbationException))
                        {
                            abort_canary = true;
                        }
                        for out in fx.absorb_side_effects(canary_fx) {
                            fx.outputs.push(OptOut::Domain {
                                variant_tag: CohortTag::Canary(cgen),
                                out,
                            });
                        }
                    }
                    Err(_) => {
                        abort_canary = true;
                    }
                }
            }
            if abort_canary {
                self.canary_trial = None;
                self.canary_credits.clear();
            }
        }

        Ok(fx)
    }

    fn patch(&mut self, env: Self::Patch) -> Result<RevisionState, Alarm> {
        match env {
            SelfOptPatch::TargetPatch(inner) => {
                let st = self.target.patch(inner)?;
                let actual_gen = self.target.generation();
                if st.is_probation() {
                    self.probation_gen = Some(actual_gen);
                } else {
                    self.probation_gen = None;
                    self.lkg_gen = actual_gen;
                }
                self.target_state = st.clone();
                Ok(st)
            }
            SelfOptPatch::ConfigureTrial {
                min_canary_cohorts,
                min_relative_gain,
            } => {
                self.min_canary_cohorts = min_canary_cohorts.max(1);
                self.min_relative_gain = min_relative_gain;
                Ok(self.target_state.clone())
            }
        }
    }
}
