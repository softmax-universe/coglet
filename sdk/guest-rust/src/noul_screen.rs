//! Opt-in, recorded raw-P(true) screening before a separate legal Choice.
//!
//! Pure local values only: no provider, host, execution, retries or authority.
//! The caller owns legality, recording/request binding and execution-time grants.
//! This is not certainty routing: low P(true) skips, even if P(false) is high.

use crate::decision::{
    AnswerError, ChoiceAnswer, Fallback, LegalMenu, MenuError, Probability, Selection,
};

/// Hard ceilings, matching existing Choice menus. IDs are exact UTF-8 labels,
/// not normalized strings or wire action IDs. Candidate payloads stay borrowed.
pub const MAX_CANDIDATES: usize = 255;
pub const MAX_ID_BYTES: usize = 1024;
pub const MAX_REPLIES: usize = MAX_CANDIDATES;
/// Output has at most 255 borrowed entries and 261120 referenced label bytes;
/// payload bytes are neither inspected nor copied. No serialized output exists.
pub const MAX_OUTPUT_ENTRIES: usize = MAX_CANDIDATES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Proceed { p_true: u32 },
    Skip { p_true: u32 },
    Fallback(AnswerError),
}

impl Screen {
    /// Recommendation only, never permission to call or execute.
    pub fn recommends_call(self) -> bool {
        matches!(self, Self::Proceed { .. })
    }
}

/// Surface-compatible raw P(true) comparison in integer millionths. Equality
/// passes, including 0 at threshold 0 and 500000 at threshold 500000. Unlike
/// `route_noul`, this does not infer a confident truth value. Invalid/missing,
/// wrong-kind, noninteger or undecodable input must map to Malformed; backend
/// failure maps to Backend. Neither failure recommends proceeding.
pub fn screen_noul(answer: Result<u32, AnswerError>, threshold: Probability) -> Screen {
    match answer {
        Err(error) => Screen::Fallback(error),
        Ok(raw) if Probability::new(raw).is_err() => Screen::Fallback(AnswerError::Malformed),
        Ok(raw) if raw >= threshold.millionths() => Screen::Proceed { p_true: raw },
        Ok(raw) => Screen::Skip { p_true: raw },
    }
}

/// One already-recorded atomic Noul answer for one exact candidate label.
/// This is a local borrowed view, not a decoder or a new wire format.
#[derive(Clone, Copy, Debug)]
pub struct NoulReply<'a> {
    pub id: &'a str,
    pub answer: Result<u32, AnswerError>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenError {
    Menu(MenuError),
    /// Too many replies or oversized/empty reply labels.
    Bounds,
    /// Duplicate, missing, unknown identities or invalid raw probabilities.
    Malformed,
    /// Entire batch escalates on a recorded failure; no partial menu escapes.
    Failed(AnswerError),
}

/// Stable survivor menu in original caller order, irrespective of reply order.
/// No ranking/tie-breaking is invented: Choice retains its recorded choice.
#[derive(Debug)]
pub struct ScreenedMenu<'a, T> {
    entries: Vec<(&'a str, &'a T)>,
}

impl<'a, T> ScreenedMenu<'a, T> {
    pub fn labels(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.entries.iter().map(|(id, _)| *id)
    }

    /// Existing Choice validation and threshold policy over survivors only.
    /// Zero/one survivor always escalates (LowConfidence), never auto-selects.
    /// The caller can prepare/record a separate Choice only when >=2 survive.
    /// Distribution/choice IDs must refer to this exact screened menu, not the
    /// original menu. Recheck legality/grants independently before any effect.
    pub fn select(
        &self,
        answer: Result<ChoiceAnswer<'_>, AnswerError>,
        threshold: Probability,
    ) -> Selection<'a, T> {
        if self.entries.len() < 2 {
            return Selection::Fallback(Fallback::LowConfidence);
        }
        // Bound even malformed downstream inputs before core validation scans.
        if let Ok(answer) = answer {
            if answer.probabilities.len() > MAX_REPLIES
                || answer.choice.is_empty()
                || answer.choice.len() > MAX_ID_BYTES
                || answer
                    .probabilities
                    .iter()
                    .any(|(id, _)| id.is_empty() || id.len() > MAX_ID_BYTES)
            {
                return Selection::Fallback(Fallback::Malformed);
            }
        }
        let menu = LegalMenu::new(&self.entries).expect("validated survivor labels");
        match menu.select(answer, threshold) {
            Selection::Selected(candidate) => Selection::Selected(*candidate),
            Selection::Fallback(reason) => Selection::Fallback(reason),
        }
    }
}

/// Validate the ENTIRE input atomically before producing any survivor menu.
/// Candidate menus require 2..=255 unique nonempty labels of <=1024 UTF-8 bytes.
/// Exactly one reply per candidate is required (<=255, same ID byte bound).
/// Invalid probabilities/answer sets fail as Malformed before recorded errors;
/// recorded errors escalate in candidate order, independent of reply ordering.
/// Low raw P(true) skips, not approval or a failed-backend fallback. No survivor
/// is selected here; even one survivor still requires explicit caller escalation.
/// Output borrows labels/payloads, with at most MAX_OUTPUT_ENTRIES entries.
pub fn screen_menu<'a, T>(
    candidates: &'a [(&'a str, T)],
    replies: &[NoulReply<'_>],
    threshold: Probability,
) -> Result<ScreenedMenu<'a, T>, ScreenError> {
    let menu = LegalMenu::new(candidates).map_err(ScreenError::Menu)?;
    if replies.len() > MAX_REPLIES
        || replies
            .iter()
            .any(|reply| reply.id.is_empty() || reply.id.len() > MAX_ID_BYTES)
    {
        return Err(ScreenError::Bounds);
    }
    if replies.len() != candidates.len() {
        return Err(ScreenError::Malformed);
    }
    // Finite quadratic scans (<=255 each) preserve exact identity semantics
    // without ambient hashing/randomness or allocating caller-controlled text.
    for (index, reply) in replies.iter().enumerate() {
        if !menu.labels().any(|id| id == reply.id)
            || replies[..index].iter().any(|prior| prior.id == reply.id)
            || reply.answer.is_ok_and(|raw| Probability::new(raw).is_err())
        {
            return Err(ScreenError::Malformed);
        }
    }
    let mut entries = Vec::with_capacity(candidates.len());
    for (id, candidate) in candidates {
        let reply = replies
            .iter()
            .find(|reply| reply.id == *id)
            .expect("complete reply set");
        match screen_noul(reply.answer, threshold) {
            Screen::Proceed { .. } => entries.push((*id, candidate)),
            Screen::Skip { .. } => (),
            Screen::Fallback(error) => return Err(ScreenError::Failed(error)),
        }
    }
    Ok(ScreenedMenu { entries })
}
