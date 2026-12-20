//! Run from the repository root:
//! cargo run --locked -q -p coglet-surface-rust --example paired_choice_eval \
//!   | python3 -B -m tools.offline decision eval -
//! Expected worse accuracy: 1/2 = 0.5, with one disagreement.
use coglet_surface_rust::decision::ChoiceAnswer;
use coglet_surface_rust::paired_choice_eval::{ChoicePair, RecordedChoice, collect};

fn main() {
    // Caller-owned legal candidates; these inert values are never executed.
    let forward = [("wait", "hold position"), ("move", "move one legal square")];
    let reverse = [forward[1], forward[0]];
    let distribution = [("wait", 500_000), ("move", 500_000)];
    let recorded = |choice| {
        Ok(ChoiceAnswer {
            choice,
            confidence: 0,
            probabilities: &distribution,
        })
    };
    let first = ChoicePair {
        forward: RecordedChoice {
            case_id: "route-1",
            input: b"original recorded state and question",
            candidates: &forward,
            answer: recorded("wait"),
        },
        reverse: RecordedChoice {
            case_id: "route-1",
            input: b"original recorded state and question",
            candidates: &reverse,
            answer: recorded("move"),
        },
        correct: "wait",
    };
    let mut second = first;
    second.forward.case_id = "route-2";
    second.reverse.case_id = "route-2";
    second.reverse.answer = recorded("wait");
    // Valid low-confidence ties remain recorded picks, not automatic fallbacks.
    // One correct + one incorrect scores zero; two correct scores one.
    let jsonl = collect(&[first, second]).expect("valid offline recordings");
    print!("{jsonl}");
    // No model calls, calibration claims, or authority to act. Real effects still
    // require the caller's current freshness, legality and grant checks.
}
