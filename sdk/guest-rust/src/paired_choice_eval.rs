//! Bounded, opt-in offline comparison of caller-recorded Choice decisions.
//!
//! This is a value API, not the surface SDK's paired-order JSONL collector or
//! Go's callback collector. It never asks a provider, executes a candidate, writes
//! a record, routes by confidence, or infers an outcome. The caller owns case
//! identity, identical input bytes, legality, observed outcome comparability and
//! privacy. Higher caller-supplied outcome values mean better, within each case
//! only. These observations do not establish model quality or calibration.
//!
//! ```
//! use coglet_guest_rust::{decision::ChoiceAnswer, paired_choice_eval::*};
//! let cases = [Case {
//!     id: "turn-1", input: b"recorded question and state",
//!     candidates: &["wait", "move"], outcomes: &[("wait", 0), ("move", 1)],
//! }];
//! let probabilities = [("wait", 500_000), ("move", 500_000)];
//! let record = |choice| RecordedChoice {
//!     case_id: "turn-1", input: cases[0].input,
//!     answer: Some(ChoiceAnswer { choice, probabilities: &probabilities, confidence: 0 }),
//! };
//! let left = [record("move")];
//! let right = [record("wait")];
//! let report = evaluate(&cases, &left, &right)?;
//! assert_eq!(report.wins, 1);
//! assert_eq!(report.comparable, 1);
//! assert_eq!(report.rows[0].verdict, Verdict::Win);
//! # Ok::<(), EvalError>(())
//! ```

use crate::decision::{ChoiceAnswer, LegalMenu, Probability, Selection};
use std::collections::BTreeMap;

/// Each input slice is independently limited; original input bytes and all label
/// occurrences across the three slices share the byte budget.
pub const MAX_CASES: usize = 5_000;
pub const MAX_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_LABEL_BYTES: usize = 1_024;
/// Outcomes are exact signed integer units, never floats or inferred rewards.
pub const MAX_OUTCOME: i32 = 1_000_000;

/// One explicit legal menu and a possibly incomplete set of recorded outcomes.
/// Outcomes are comparable only within this case, not across cases. Omitted
/// outcomes remain unknown; they are not zero or losses.
#[derive(Clone, Copy, Debug)]
pub struct Case<'a> {
    pub id: &'a str,
    pub input: &'a [u8],
    pub candidates: &'a [&'a str],
    pub outcomes: &'a [(&'a str, i32)],
}

/// One presentation already recorded by the caller. `None` means explicit
/// abstention, not a malformed or failed backend call. Map decoding failures to
/// a refusal before calling this API; never turn them into abstentions.
/// Fixed-point confidence/distribution values follow the guest decision helper.
/// Float decoders must reject nonfinite/out-of-range values before conversion.
#[derive(Clone, Copy, Debug)]
pub struct RecordedChoice<'a> {
    pub case_id: &'a str,
    pub input: &'a [u8],
    pub answer: Option<ChoiceAnswer<'a>>,
}

/// Content-free whole-operation refusal. No partial report or caller mutation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvalError {
    Empty,
    Bound,
    Label,
    DuplicateCase,
    UnknownCase,
    MismatchedInput,
    Menu,
    Outcome,
    Answer,
}

/// Direction is left relative to right. Missing records/outcomes are unknown,
/// not abstention, tie or loss. Explicit abstention is never comparable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Win,
    Tie,
    Loss,
    Abstain,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub case_id: &'a str,
    pub verdict: Verdict,
    pub missing_left: bool,
    pub missing_right: bool,
    /// A present, non-abstaining selection without a supplied outcome.
    pub missing_left_outcome: bool,
    pub missing_right_outcome: bool,
}

/// Exact counts, no rates or extrapolation. Rows are sorted by exact case ID
/// (no normalization). `comparable = wins + ties + losses`; all case rows fall
/// into exactly one verdict. Coverage counters can overlap within a row.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Report<'a> {
    pub rows: Vec<Row<'a>>,
    pub comparable: u32,
    pub wins: u32,
    pub ties: u32,
    pub losses: u32,
    pub abstain: u32,
    pub unknown: u32,
    pub missing_left: u32,
    pub missing_right: u32,
    pub missing_left_outcome: u32,
    pub missing_right_outcome: u32,
}

fn bytes(total: &mut usize, size: usize) -> Result<(), EvalError> {
    *total = total
        .checked_add(size)
        .filter(|n| *n <= MAX_BYTES)
        .ok_or(EvalError::Bound)?;
    Ok(())
}

fn label(total: &mut usize, value: &str) -> Result<(), EvalError> {
    if value.is_empty() || value.len() > MAX_LABEL_BYTES {
        return Err(EvalError::Label);
    }
    bytes(total, value.len())
}

fn increment(count: &mut u32) -> Result<(), EvalError> {
    *count = count.checked_add(1).ok_or(EvalError::Bound)?;
    Ok(())
}

fn records<'a>(
    supplied: &'a [RecordedChoice<'a>],
    cases: &BTreeMap<&str, &Case<'a>>,
    total: &mut usize,
) -> Result<BTreeMap<&'a str, &'a RecordedChoice<'a>>, EvalError> {
    let mut indexed = BTreeMap::new();
    for record in supplied {
        label(total, record.case_id)?;
        bytes(total, record.input.len())?;
        let case = cases.get(record.case_id).ok_or(EvalError::UnknownCase)?;
        if indexed.insert(record.case_id, record).is_some() {
            return Err(EvalError::DuplicateCase);
        }
        if record.input != case.input {
            return Err(EvalError::MismatchedInput);
        }
        if let Some(answer) = record.answer {
            if answer.probabilities.len() != case.candidates.len() {
                return Err(EvalError::Answer);
            }
            label(total, answer.choice)?;
            for (key, _) in answer.probabilities {
                label(total, key)?;
            }
            let entries: Vec<_> = case.candidates.iter().map(|id| (*id, ())).collect();
            let menu = LegalMenu::new(&entries).map_err(|_| EvalError::Menu)?;
            // Zero threshold preserves valid low-confidence/tied observations.
            if !matches!(
                menu.select(Ok(answer), Probability::new(0).unwrap()),
                Selection::Selected(_)
            ) {
                return Err(EvalError::Answer);
            }
        }
    }
    Ok(indexed)
}

/// Compare left and right by exact case IDs, never by slice position. Empty
/// sides are valid missing coverage; empty case sets refuse. Extra IDs, duplicate
/// IDs (within either side or cases), mismatched input, invalid menus/outcomes,
/// illegal choices, and malformed confidence/distributions refuse the entire
/// operation, including invalid records whose counterpart is missing.
///
/// Each slice is capped at 5,000 entries; menus at 2..=255 unique nonempty labels
/// of at most 1,024 UTF-8 bytes; outcomes at the menu length and +/-1,000,000.
/// All supplied data is validated before constructing any report. There are no
/// callbacks or host effects. Missing coverage takes precedence over abstention.
pub fn evaluate<'a>(
    cases: &'a [Case<'a>],
    left: &'a [RecordedChoice<'a>],
    right: &'a [RecordedChoice<'a>],
) -> Result<Report<'a>, EvalError> {
    if cases.is_empty() {
        return Err(EvalError::Empty);
    }
    if cases.len() > MAX_CASES || left.len() > MAX_CASES || right.len() > MAX_CASES {
        return Err(EvalError::Bound);
    }
    let mut total = 0;
    let mut indexed = BTreeMap::new();
    for case in cases {
        label(&mut total, case.id)?;
        bytes(&mut total, case.input.len())?;
        if indexed.insert(case.id, case).is_some() {
            return Err(EvalError::DuplicateCase);
        }
        if !(2..=255).contains(&case.candidates.len()) {
            return Err(EvalError::Menu);
        }
        if case.outcomes.len() > case.candidates.len() {
            return Err(EvalError::Outcome);
        }
        for id in case.candidates {
            label(&mut total, id)?;
        }
        let entries: Vec<_> = case.candidates.iter().map(|id| (*id, ())).collect();
        LegalMenu::new(&entries).map_err(|_| EvalError::Menu)?;
        let mut outcomes = BTreeMap::new();
        for (id, value) in case.outcomes {
            label(&mut total, id)?;
            if !case.candidates.contains(id)
                || !(-MAX_OUTCOME..=MAX_OUTCOME).contains(value)
                || outcomes.insert(id, value).is_some()
            {
                return Err(EvalError::Outcome);
            }
        }
    }
    let left = records(left, &indexed, &mut total)?;
    let right = records(right, &indexed, &mut total)?;
    let mut report = Report::default();
    for (id, case) in indexed {
        let l = left.get(id);
        let r = right.get(id);
        let outcome = |record: Option<&&RecordedChoice<'_>>| {
            record.and_then(|r| r.answer).and_then(|a| {
                case.outcomes
                    .iter()
                    .find(|(key, _)| *key == a.choice)
                    .map(|(_, value)| *value)
            })
        };
        let lo = outcome(l);
        let ro = outcome(r);
        let mut row = Row {
            case_id: id,
            verdict: Verdict::Unknown,
            missing_left: l.is_none(),
            missing_right: r.is_none(),
            missing_left_outcome: l.is_some_and(|r| r.answer.is_some()) && lo.is_none(),
            missing_right_outcome: r.is_some_and(|r| r.answer.is_some()) && ro.is_none(),
        };
        row.verdict = if row.missing_left
            || row.missing_right
            || row.missing_left_outcome
            || row.missing_right_outcome
        {
            increment(&mut report.unknown)?;
            Verdict::Unknown
        } else if let (Some(lo), Some(ro)) = (lo, ro) {
            increment(&mut report.comparable)?;
            match lo.cmp(&ro) {
                std::cmp::Ordering::Greater => {
                    increment(&mut report.wins)?;
                    Verdict::Win
                }
                std::cmp::Ordering::Equal => {
                    increment(&mut report.ties)?;
                    Verdict::Tie
                }
                std::cmp::Ordering::Less => {
                    increment(&mut report.losses)?;
                    Verdict::Loss
                }
            }
        } else {
            increment(&mut report.abstain)?;
            Verdict::Abstain
        };
        for (missing, count) in [
            (row.missing_left, &mut report.missing_left),
            (row.missing_right, &mut report.missing_right),
            (row.missing_left_outcome, &mut report.missing_left_outcome),
            (row.missing_right_outcome, &mut report.missing_right_outcome),
        ] {
            if missing {
                increment(count)?;
            }
        }
        report.rows.push(row);
    }
    Ok(report)
}
