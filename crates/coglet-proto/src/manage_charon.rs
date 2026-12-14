//! Opt-in host-owned CHARON admission, composed over `ManageAdmit`.
//!
//! The authoritative trees are separate from the proposal snapshot. At effect
//! time we hash the actual code and compare the entire data tree, not a revision
//! or observation supplied by a guest. One exclusive borrow spans this check,
//! patch preparation and publication. This in-memory boundary performs no I/O;
//! durable receivers must hold their existing writer lock across loading these
//! trees and atomically persisting the trees, epochs, watermark and receipts.
//! Existing receivers and the frozen patch wire are unchanged.
use crate::{
    manage_admit::{Admit, AdmitError, ManageAdmit, Snapshot},
    manage_canary::{CanaryFixture, Disposition, GateError, finish_unattended},
    manage_patch::{Patch, PatchError, code_tree_hash},
};
use std::collections::BTreeMap;

/// Actual host storage, never a guest's cached observations. Only the trusted
/// host may mutate these maps; a durable adapter must read them under its lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostTrees {
    pub code: BTreeMap<String, String>,
    pub data: BTreeMap<String, String>,
}
impl HostTrees {
    fn snapshot(&self) -> Result<Snapshot, PatchError> {
        Snapshot::new(self.code.clone(), self.data.clone())
    }

    fn matches(&self, snapshot: &Snapshot) -> Result<bool, PatchError> {
        // Recompute even when the stored proposal revision still looks current.
        Ok(code_tree_hash(&self.code)? == snapshot.revision() && &self.data == snapshot.data())
    }
}

/// Non-cloneable, instance-bound approval, consumed on every effect attempt,
/// including failures of the independent state check.
#[derive(Debug)]
pub struct CharonAdmit(Admit);

/// Host boundary with separate authoritative storage and admission history.
/// No mutable access to the inner `ManageAdmit` is exposed: it cannot be used
/// to apply a patch while bypassing the independent pre-effect check.
#[derive(Debug)]
pub struct ManageCharon {
    authoritative: HostTrees,
    admission: ManageAdmit,
}
impl ManageCharon {
    pub fn new(authoritative: HostTrees, watermark: u64) -> Result<Self, PatchError> {
        let admission = ManageAdmit::new(authoritative.snapshot()?, watermark);
        Ok(Self {
            authoritative,
            admission,
        })
    }

    pub fn authoritative(&self) -> &HostTrees {
        &self.authoritative
    }

    /// Trusted host's out-of-band storage writer (not a guest operation).
    /// Deliberately does not update the approval's cached proposal snapshot.
    pub fn authoritative_mut(&mut self) -> &mut HostTrees {
        &mut self.authoritative
    }

    pub fn watermark(&self) -> u64 {
        self.admission.watermark()
    }

    pub fn retained_g0(&self) -> Option<&Snapshot> {
        self.admission.retained_g0()
    }

    pub fn set_authorized(&mut self, authorized: bool) -> Result<(), AdmitError> {
        self.admission.set_authorized(authorized)
    }

    /// The host authenticates this immutable contributor receipt. No guest
    /// code/data observations are accepted as arguments to admission or effect.
    pub fn admit(&mut self, receipt: &str, patch: &Patch) -> Result<CharonAdmit, AdmitError> {
        self.check_live()?;
        self.admission.admit(receipt, patch).map(CharonAdmit)
    }

    fn check_live(&self) -> Result<(), AdmitError> {
        if !self.authoritative.matches(self.admission.live())? {
            return Err(AdmitError::Stale);
        }
        Ok(())
    }

    /// Consumes approval on attempt. The verifier receives only the candidate
    /// code; it cannot borrow the authoritative trees during this transaction.
    pub fn patch(
        &mut self,
        approval: CharonAdmit,
        receipt: &str,
        patch: &Patch,
        hub: &str,
        coglet: &str,
        verify_executable: impl FnOnce(&BTreeMap<String, String>) -> Result<(), PatchError>,
    ) -> Result<(), AdmitError> {
        self.check_live()?;
        self.admission
            .patch(&approval.0, receipt, patch, hub, coglet, verify_executable)?;
        self.publish();
        Ok(())
    }

    /// Legitimate data transitions update both copies and invalidate approvals.
    pub fn replace_data(&mut self, data: BTreeMap<String, String>) -> Result<(), AdmitError> {
        self.check_live()?;
        self.admission.replace_data(data)?;
        self.publish();
        Ok(())
    }

    /// Preserve the existing canary and immutable g=0 rollback semantics.
    /// Failed probation restores g=0 even if out-of-band writes corrupted live
    /// storage; promotion, unlike rollback, must pass the independent check.
    pub fn finish_unattended(
        &mut self,
        passed: bool,
        fixture: &CanaryFixture,
        judge: impl FnMut(&[String]) -> u32,
    ) -> Result<Disposition, GateError> {
        if passed {
            self.check_live()?;
        }
        let disposition = finish_unattended(&mut self.admission, passed, fixture, judge)?;
        self.publish();
        Ok(disposition)
    }

    fn publish(&mut self) {
        self.authoritative = HostTrees {
            code: self.admission.live().code().clone(),
            data: self.admission.live().data().clone(),
        };
    }
}
