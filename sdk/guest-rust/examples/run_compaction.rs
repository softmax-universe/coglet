//! Run with: cargo run --locked -p coglet-guest-rust --example run_compaction
use coglet_guest_rust::run_compaction::{ActiveTail, Binding, History, Limits, Run, plan};

fn main() {
    // The caller owns the records and accounting; these positions are record
    // indices, not implicit timestamps. Planning never reads these bytes.
    let records = [
        "old question",
        "old answer",
        "recent question",
        "recent answer",
        "in flight",
    ];
    let binding = Binding {
        history_id: "demo".into(),
        revision: 1,
    };
    let runs = [
        Run {
            id: "old".into(),
            range: 0..2,
            cost: 10,
        },
        Run {
            id: "recent".into(),
            range: 2..4,
            cost: 10,
        },
    ];
    let history = History {
        binding: binding.clone(),
        range: 0..5,
        runs: &runs,
        active: ActiveTail {
            id: "incomplete".into(),
            range: 4..5,
            cost: 5,
        },
    };
    let proposal = plan(
        &history,
        &binding,
        Limits {
            runs_kept: 1,
            retained_cost: 15,
            frozen_cost: 10,
        },
    )
    .expect("legal whole-run prefix");
    assert_eq!(proposal.frozen, 0..2);
    assert_eq!(proposal.retained_cost, 15);
    assert_eq!(proposal.binding, binding);
    // An application must recheck its own history ID/revision before using this
    // proposal. Here the caller only inspects the range; it deletes nothing.
    assert_eq!(
        &records[proposal.frozen.start as usize..proposal.frozen.end as usize],
        &["old question", "old answer"]
    );
    assert_eq!(records[4], "in flight");
    println!(
        "frozen={:?}; retained_cost={}; records unchanged={}",
        proposal.frozen,
        proposal.retained_cost,
        records.len()
    );
}
