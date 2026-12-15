//! Opt-in offline collection of caller-recorded Choice pairs.
//!
//! No model, action, retry, scheduling, or authority is provided. The caller owns
//! the legal candidates, ground truth and exact original input bytes. Current
//! freshness, legality, grants and effect checks remain the caller's responsibility.
//! Output is the existing `tools/decision-eval/report.py` JSONL schema, not a wire
//! capability. Nothing is written until the entire batch succeeds.
//!
//! Choices are observations, not confidence routing: valid ties and low-confidence
//! answers are included unchanged, never replaced with an argmax or fallback.
//! Confidence is not claimed to be calibrated; this collector makes no claim of
//! reducing position bias. Failed or malformed answers refuse the whole batch.

use crate::decision::{AnswerError, ChoiceAnswer, Escalation, LegalMenu, Probability, Route};
use serde::Serialize;

/// Match the existing offline report's 10,000-record and 4 MiB limits.
pub const MAX_PAIRS: usize = 5_000;
pub const MAX_BYTES: usize = 4 * 1024 * 1024;

/// A projection of one caller-recorded presentation. Candidate values are only
/// borrowed and never inspected or executed. `input` is the exact original state
/// and question bytes excluding menu order; it must match across the pair.
/// The caller must map wrong-kind/undecodable answers to `Malformed` and failed
/// calls to `Backend`. Fixed-point millionths cannot represent NaN or infinity;
/// conversion from floating point must reject nonfinite values before casting.
#[derive(Clone, Copy, Debug)]
pub struct RecordedChoice<'a, T> {
    pub case_id: &'a str,
    pub input: &'a [u8],
    pub candidates: &'a [(&'a str, T)],
    pub answer: Result<ChoiceAnswer<'a>, AnswerError>,
}

/// Both recorded presentations are supplied together; no partial-pair API exists.
#[derive(Clone, Copy, Debug)]
pub struct ChoicePair<'a, T> {
    pub forward: RecordedChoice<'a, T>,
    pub reverse: RecordedChoice<'a, T>,
    pub correct: &'a str,
}

/// Content-free failures do not echo potentially private caller records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollectError {
    Empty,
    Bound,
    Label,
    DuplicateCase,
    MismatchedCase,
    MismatchedInput,
    Menu,
    MismatchedMenu,
    Correct,
    Answer(Escalation),
}

#[derive(Serialize)]
struct Record<'a> {
    case_id: &'a str,
    order: &'a str,
    candidates: Vec<&'a str>,
    correct: &'a str,
    choice: &'a str,
}

// Match Python's Unicode isspace, including U+001C..U+001F (which Rust's
// is_whitespace does not include). Rust strings already exclude surrogates.
fn label_valid(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 4 * 128
        && label.chars().count() <= 128
        && !label
            .chars()
            .all(|c| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

fn validate_answer<T>(record: &RecordedChoice<'_, T>) -> Result<(), CollectError> {
    let menu = LegalMenu::new(record.candidates).map_err(|_| CollectError::Menu)?;
    match menu.select(record.answer, Probability::new(0).expect("zero is valid")) {
        Route::Ready(_) => Ok(()),
        Route::Escalate(reason) => Err(CollectError::Answer(reason)),
    }
}

/// Collect a bounded batch as UTF-8 JSONL accepted by the existing offline report.
///
/// Refuses empty/over-5,000-pair batches, duplicate case IDs, invalid report
/// labels, non-reversed menus, mismatched case/input, unoffered truth, and any
/// invalid answer. Total original-input bytes (both presentations counted) and
/// output bytes are independently capped at 4 MiB. The result is atomic: an error
/// returns no JSONL, even if a later pair fails. Inputs remain byte-identical.
/// Distributions may list labels in any order, but must cover the complete menu
/// exactly once and sum to 1,000,000, as checked by the existing decision helper.
/// Case IDs and labels are compared exactly without Unicode normalization.
pub fn collect<T>(pairs: &[ChoicePair<'_, T>]) -> Result<String, CollectError> {
    if pairs.is_empty() {
        return Err(CollectError::Empty);
    }
    if pairs.len() > MAX_PAIRS {
        return Err(CollectError::Bound);
    }
    let mut input_bytes = 0usize;
    let mut output = String::new();
    for (index, pair) in pairs.iter().enumerate() {
        let (forward, reverse) = (&pair.forward, &pair.reverse);
        // Bound bytes before comparing or examining original input.
        for record in [forward, reverse] {
            input_bytes = input_bytes
                .checked_add(record.input.len())
                .filter(|&size| size <= MAX_BYTES)
                .ok_or(CollectError::Bound)?;
            if !label_valid(record.case_id) || !label_valid(pair.correct) {
                return Err(CollectError::Label);
            }
            // Check size before scanning labels or building an output record.
            if !(2..=255).contains(&record.candidates.len()) {
                return Err(CollectError::Menu);
            }
            if !record.candidates.iter().all(|(id, _)| label_valid(id)) {
                return Err(CollectError::Label);
            }
            validate_answer(record)?;
        }
        if forward.case_id != reverse.case_id {
            return Err(CollectError::MismatchedCase);
        }
        if pairs[..index]
            .iter()
            .any(|p| p.forward.case_id == forward.case_id)
        {
            return Err(CollectError::DuplicateCase);
        }
        if forward.input != reverse.input {
            return Err(CollectError::MismatchedInput);
        }
        if forward.candidates.len() != reverse.candidates.len()
            || !forward
                .candidates
                .iter()
                .zip(reverse.candidates.iter().rev())
                .all(|((a, _), (b, _))| a == b)
        {
            return Err(CollectError::MismatchedMenu);
        }
        if !forward.candidates.iter().any(|(id, _)| *id == pair.correct) {
            return Err(CollectError::Correct);
        }
        for (order, record) in [("forward", forward), ("reverse", reverse)] {
            // Validation above guarantees this is a successful recorded answer.
            let answer = record.answer.map_err(|_| CollectError::Menu)?;
            let line = serde_json::to_string(&Record {
                case_id: record.case_id,
                order,
                candidates: record.candidates.iter().map(|(id, _)| *id).collect(),
                correct: pair.correct,
                choice: answer.choice,
            })
            .expect("string-only records are JSON serializable");
            if output.len() + line.len() + 1 > MAX_BYTES {
                return Err(CollectError::Bound);
            }
            output.push_str(&line);
            output.push('\n');
        }
    }
    Ok(output)
}
