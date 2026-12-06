//! Protected embedding assertion, never inferred from code equality or replay.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum PrivateStateDecision {
    /// Destination consumes surviving state without undoing data/effects; forward
    /// review also preserves retained LKG's ability to consume candidate writes.
    PreserveSurvivingStateWithoutUndo,
    RequiresDataUndo,
    Uncertain,
}
/// Out-of-band local review of the complete exact transition, not a wire input,
/// migration inference, gate, receiver lease or grant. Reverse restore requires
/// its own decision. No Deserialize or Default: absence is not approval.
/// ```compile_fail
/// let _: coglet_hub::build::operator::PrivateStateReview = serde_json::from_str("{}").unwrap();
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
pub(super) fn check_review(review: Option<&PrivateStateReview>, scope: &BuildScope) -> Result<()> {
    if scope.base.is_some() {
        review.ok_or(Error::Denied)?.check(scope)?;
    }
    Ok(())
}
