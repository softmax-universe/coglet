//! Protected local review of surviving private state, not another gate or grant.
use super::*;

/// An explicit semantic decision by the protected embedding reviewer. This does
/// not infer compatibility from code identity, manifest admission, a migration
/// file's absence, Factory completion, native replay or human approval.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum PrivateStateDecision {
    /// The exact destination can consume surviving state without undoing private
    /// data or external effects. For promotion this includes maintaining the
    /// retained LKG's ability to consume legitimate candidate-produced state.
    PreserveSurvivingStateWithoutUndo,
    RequiresDataUndo,
    Uncertain,
}

/// Protected configuration, NEVER an operator request. No Deserialize or Default:
/// every installed transition needs an explicit review of the complete exact
/// destination build and current source tree. A reverse restore needs its OWN
/// decision against the failed tree and Kernel-selected retained build.
///
/// This is a review assertion, not automatic program/state analysis, live guest
/// grant admission, a receiver lease, a gate report, or promotion permission.
/// The embedding must authenticate/provision the review out of band, just as it
/// provisions OperatorPin. No public constructor can authenticate a remote user.
///
/// ```compile_fail
/// let _: coglet_hub::build::operator::PrivateStateReview =
///     serde_json::from_str("{}").unwrap();
/// ```
#[derive(Clone, Debug, Serialize)]
pub struct PrivateStateReview {
    pub scope: BuildScope,
    pub evidence_ref: String,
    pub decision: PrivateStateDecision,
}
impl PrivateStateReview {
    pub(super) fn check(&self, scope: &BuildScope) -> Result<()> {
        if self.scope != *scope
            || scope.base.is_none()
            || scope.base.as_ref() == Some(&scope.candidate)
            || self.evidence_ref.is_empty()
            || self.evidence_ref.len() > 1024
            || !self
                .evidence_ref
                .bytes()
                .all(|b| (0x21..=0x7e).contains(&b))
            || self.decision != PrivateStateDecision::PreserveSurvivingStateWithoutUndo
        {
            return Err(Error::Denied);
        }
        Ok(())
    }
}

/// Absence is deliberately not an affirmative protected decision. Initial
/// installation is separate; it has no retained base and cannot issue an installed
/// qualification. Never use this helper to infer state safety from exact bytes.
pub(super) fn check_installed_review(
    review: Option<&PrivateStateReview>,
    scope: &BuildScope,
) -> Result<()> {
    if scope.base.is_some() {
        review.ok_or(Error::Denied)?.check(scope)?;
    }
    Ok(())
}
