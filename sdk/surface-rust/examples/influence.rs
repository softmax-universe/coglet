//! Caller-authorized records only; no requests, persistence or automatic injection.
use coglet_surface_rust::influence::{Candidate, Ledger};
fn main() {
    let records = [
        (
            "a-unhelpful",
            "Guess the deployment flags.",
            "caller-source-A",
        ),
        (
            "b-helpful",
            "Use the checked deployment runbook.",
            "caller-source-B",
        ),
    ];
    let unchanged = records;
    let candidates: Vec<_> = records
        .iter()
        .map(|r| Candidate {
            id: r.0.into(),
            revision: 1,
        })
        .collect();
    let mut ledger = Ledger::new();
    assert_eq!(ledger.rank(&candidates).unwrap()[0].id, "a-unhelpful");
    for episode in 1..=50 {
        ledger.serve(episode, &candidates).unwrap();
        ledger.record_outcome(episode, "b-helpful", 1, 900).unwrap();
        ledger
            .record_outcome(episode, "a-unhelpful", 1, -900)
            .unwrap();
    }
    let ranked = ledger.serve(51, &candidates).unwrap();
    assert_eq!(ranked[0].id, "b-helpful");
    assert_eq!(records, unchanged);
    // Explicit caller assembly of planning observations, preserving literal text and
    // provenance. The planner chooses an action locally; nothing executes it here.
    let observations: Vec<_> = ranked
        .iter()
        .map(|hit| records.iter().find(|r| r.0 == hit.id).unwrap())
        .collect();
    let planned_action = match observations[0].0 {
        "b-helpful" => "consult-runbook",
        _ => "request-human-check",
    };
    assert_eq!(planned_action, "consult-runbook");
    println!(
        "50 outcomes: {} above {}; plan={planned_action}",
        ranked[0].id, ranked[1].id
    );
}
