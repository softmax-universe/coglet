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
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn state_review_requires_exact_explicit_surviving_state_decision() {
        let scope = BuildScope {
            coglet: "coglet:test".into(),
            repo: "repo:test".into(),
            base: Some("11".repeat(32)),
            candidate: "22".repeat(32),
            policy_revision: "aa".repeat(16),
            wasm_sha256: "33".repeat(32),
            manifest_sha256: "44".repeat(32),
            r3_evidence_sha256: "55".repeat(32),
        };
        let mut review = PrivateStateReview {
            scope: scope.clone(),
            evidence_ref: "review:exact-build".into(),
            decision: PrivateStateDecision::PreserveSurvivingStateWithoutUndo,
        };
        assert!(check_review(None, &scope).is_err());
        check_review(Some(&review), &scope).unwrap();
        for decision in [
            PrivateStateDecision::Uncertain,
            PrivateStateDecision::RequiresDataUndo,
        ] {
            review.decision = decision;
            assert!(review.check(&scope).is_err());
        }
        review.decision = PrivateStateDecision::PreserveSurvivingStateWithoutUndo;
        for field in 0..8 {
            let mut wrong = scope.clone();
            match field {
                0 => wrong.coglet.push('x'),
                1 => wrong.repo.push('x'),
                2 => wrong.base = None,
                3 => wrong.candidate.push('x'),
                4 => wrong.policy_revision.push('x'),
                5 => wrong.wasm_sha256.push('x'),
                6 => wrong.manifest_sha256.push('x'),
                _ => wrong.r3_evidence_sha256.push('x'),
            }
            assert!(review.check(&wrong).is_err());
        }
        for reference in [String::new(), "space invalid".into(), "x".repeat(1025)] {
            review.evidence_ref = reference;
            assert!(review.check(&scope).is_err());
        }
    }
}
