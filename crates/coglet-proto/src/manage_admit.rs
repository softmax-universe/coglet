//! Opt-in, in-memory execution-bound admission beside the frozen patch wire.
//!
//! This pure state machine is not a receiver authorization boundary. Its owner
//! must supply authenticated contributor receipts and current resource authority,
//! serialize ALL transitions under the receiver's existing commit lock, and
//! persist the whole state atomically with effects before acknowledging success.
//! Never reconstruct it from tree bytes: transition/permission epochs and spent
//! approvals are history, not content hashes. Existing receivers are unchanged.
use crate::manage_patch::{Patch, PatchError, code_tree_hash};
use std::{collections::BTreeMap, sync::Arc};

/// Retained code AND data, copied rather than regenerated for rollback (g=0).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    code: BTreeMap<String, String>,
    data: BTreeMap<String, String>,
    revision: String,
}
impl Snapshot {
    pub fn new(
        code: BTreeMap<String, String>,
        data: BTreeMap<String, String>,
    ) -> Result<Self, PatchError> {
        let revision = code_tree_hash(&code)?;
        Ok(Self {
            code,
            data,
            revision,
        })
    }
    pub fn code(&self) -> &BTreeMap<String, String> {
        &self.code
    }
    pub fn data(&self) -> &BTreeMap<String, String> {
        &self.data
    }
    pub fn revision(&self) -> &str {
        &self.revision
    }
}

/// Opaque local handle, not a wire grant or an authority credential.
#[derive(Debug, PartialEq, Eq)]
pub struct Admit {
    id: u64,
    owner: Arc<()>,
}

#[derive(Debug)]
struct Binding {
    contributor_receipt: String,
    patch_bytes: Vec<u8>,
    base_revision: String,
    transition: u64,
    permission_generation: u64,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum AdmitError {
    #[error("unknown or consumed approval")]
    Consumed,
    #[error("stale or mismatched approval")]
    Stale,
    #[error("resource authority revoked")]
    Revoked,
    #[error("probation already active or absent")]
    Probation,
    #[error("silent-collapse canary blocked promotion")]
    Canary,
    #[error("monotonic counter exhausted")]
    Exhausted,
    #[error(transparent)]
    Patch(#[from] PatchError),
}

/// One instance per receiver target; deliberately not Clone. Handles are scoped
/// to this instance. The authenticated receipt and exact bytes are rechecked at effect.
#[derive(Debug)]
pub struct ManageAdmit {
    owner: Arc<()>,
    live: Snapshot,
    prior: Option<Snapshot>,
    transition: u64,
    permission_generation: u64,
    authorized: bool,
    next_approval: u64,
    approvals: BTreeMap<u64, Binding>,
    watermark: u64,
}
impl ManageAdmit {
    pub fn new(live: Snapshot, watermark: u64) -> Self {
        Self {
            owner: Arc::new(()),
            live,
            prior: None,
            transition: 0,
            permission_generation: 0,
            authorized: false,
            next_approval: 0,
            approvals: BTreeMap::new(),
            watermark,
        }
    }
    pub fn live(&self) -> &Snapshot {
        &self.live
    }
    pub fn retained_g0(&self) -> Option<&Snapshot> {
        self.prior.as_ref()
    }
    pub fn watermark(&self) -> u64 {
        self.watermark
    }

    /// Every authority event, including repeated grants, advances history.
    /// On exhaustion refuse further authority changes without changing state.
    pub fn set_authorized(&mut self, authorized: bool) -> Result<(), AdmitError> {
        let generation = self
            .permission_generation
            .checked_add(1)
            .ok_or(AdmitError::Exhausted)?;
        self.permission_generation = generation;
        self.authorized = authorized;
        self.approvals.clear();
        Ok(())
    }

    /// Activation is not effect admission. The trusted owner supplies the
    /// contributor's immutable build receipt, never guest self-report.
    pub fn admit(&mut self, contributor_receipt: &str, patch: &Patch) -> Result<Admit, AdmitError> {
        if !self.authorized {
            return Err(AdmitError::Revoked);
        }
        if self.prior.is_some() {
            return Err(AdmitError::Probation);
        }
        if contributor_receipt.is_empty() {
            return Err(AdmitError::Stale);
        }
        let id = self
            .next_approval
            .checked_add(1)
            .ok_or(AdmitError::Exhausted)?;
        let patch_bytes =
            crate::wire::encode(patch.value()).map_err(|_| PatchError::Invalid("encoding"))?;
        self.next_approval = id;
        // A new activation supersedes every older activation, even same bytes.
        self.approvals.clear();
        self.approvals.insert(
            id,
            Binding {
                contributor_receipt: contributor_receipt.into(),
                patch_bytes,
                base_revision: self.live.revision.clone(),
                transition: self.transition,
                permission_generation: self.permission_generation,
            },
        );
        Ok(Admit {
            id,
            owner: self.owner.clone(),
        })
    }

    /// Consume on ATTEMPT (including failed checks), then prepare and commit in
    /// this exclusive borrow. There is no callback between prepare and commit.
    /// External durable owners must keep the same lock/transaction throughout.
    pub fn patch(
        &mut self,
        approval: &Admit,
        contributor_receipt: &str,
        patch: &Patch,
        hub: &str,
        coglet: &str,
        verify_executable: impl FnOnce(&BTreeMap<String, String>) -> Result<(), PatchError>,
    ) -> Result<(), AdmitError> {
        if !Arc::ptr_eq(&self.owner, &approval.owner) {
            return Err(AdmitError::Stale);
        }
        let binding = self
            .approvals
            .remove(&approval.id)
            .ok_or(AdmitError::Consumed)?;
        if !self.authorized {
            return Err(AdmitError::Revoked);
        }
        if self.prior.is_some() {
            return Err(AdmitError::Probation);
        }
        let bytes =
            crate::wire::encode(patch.value()).map_err(|_| PatchError::Invalid("encoding"))?;
        if binding.contributor_receipt != contributor_receipt
            || binding.patch_bytes != bytes
            || binding.base_revision != self.live.revision
            || binding.transition != self.transition
            || binding.permission_generation != self.permission_generation
        {
            return Err(AdmitError::Stale);
        }
        let transition = self
            .transition
            .checked_add(1)
            .ok_or(AdmitError::Exhausted)?;
        let candidate = patch.prepare(
            hub,
            coglet,
            &self.live.code,
            Some(&self.live.revision),
            self.watermark,
            verify_executable,
        )?;
        let next = Snapshot {
            code: candidate.files().clone(),
            data: self.live.data.clone(),
            revision: candidate.revision().into(),
        };
        self.watermark = candidate.generation();
        self.prior = Some(std::mem::replace(&mut self.live, next));
        self.transition = transition;
        self.approvals.clear();
        Ok(())
    }

    /// Data writes during probation cannot mutate the retained snapshot.
    pub fn replace_data(&mut self, data: BTreeMap<String, String>) -> Result<(), AdmitError> {
        let transition = self
            .transition
            .checked_add(1)
            .ok_or(AdmitError::Exhausted)?;
        self.live.data = data;
        self.transition = transition;
        self.approvals.clear();
        Ok(())
    }

    /// Failed probation always restores the exact retained trees, even if the
    /// canary is broken. No generator, inverse script or LLM is accepted here.
    /// Watermarks/epochs never roll back with content (prevents ABA replay).
    pub fn finish_probation(
        &mut self,
        passed: bool,
        calibration: &Calibration,
        judge: impl FnMut(&[String]) -> bool,
    ) -> Result<(), AdmitError> {
        if self.prior.is_none() {
            return Err(AdmitError::Probation);
        }
        let transition = self
            .transition
            .checked_add(1)
            .ok_or(AdmitError::Exhausted)?;
        if passed && !calibration.sensitive(judge) {
            return Err(AdmitError::Canary);
        }
        let prior = self.prior.take().expect("checked probation");
        if !passed {
            self.live = prior;
        }
        self.transition = transition;
        self.approvals.clear();
        Ok(())
    }
}

/// Frozen owner-supplied calibration, not editable by the candidate judge.
/// Each positive case consists ONLY of passing evidence; deletion removes all
/// of it. Golden rejection cases must remain rejected (NUCR == 0).
#[derive(Debug)]
pub struct Calibration {
    passing: Vec<Vec<String>>,
    golden_rejections: Vec<Vec<String>>,
}
impl Calibration {
    pub fn new(passing: Vec<Vec<String>>, golden_rejections: Vec<Vec<String>>) -> Self {
        Self {
            passing,
            golden_rejections,
        }
    }
    /// Boolean sensitivity: every positive must flip on signal deletion. Empty
    /// fixtures/evidence fail closed; constant accept AND reject judges fail.
    pub fn sensitive(&self, mut judge: impl FnMut(&[String]) -> bool) -> bool {
        !self.passing.is_empty()
            && !self.golden_rejections.is_empty()
            && self
                .passing
                .iter()
                .all(|evidence| !evidence.is_empty() && judge(evidence) && !judge(&[]))
            && self
                .golden_rejections
                .iter()
                .all(|evidence| !judge(evidence))
    }
}
