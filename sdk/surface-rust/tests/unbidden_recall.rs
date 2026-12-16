use coglet_surface_rust::recall_selection::{self, RecallQuery, RecallRecord, DAY_MS};
use coglet_surface_rust::unbidden_recall::{preview, CooldownState, Error};

fn record(id: &str, text: &str) -> RecallRecord {
    RecallRecord {
        id: id.into(),
        text: text.into(),
        tags: vec![],
        weight_permille: 1000,
        pinned: true,
        last_used_ms: 0,
        stability_ms: DAY_MS,
    }
}
fn query(text: &str) -> RecallQuery {
    RecallQuery {
        text: text.into(),
        tags: vec![],
        seed: 42,
        limit: 8,
        forgetfulness_permille: 1000,
    }
}

#[test]
fn selects_at_most_one_matching_record() {
    let records = vec![
        record("b", "door"),
        record("a", "door promise"),
        record("c", "rain"),
    ];
    let q = query("door promise");
    let mut state = CooldownState::new(2, 10).unwrap();
    let before = state.clone();
    let hit = preview(&records, &q, 0, &state).unwrap().unwrap();
    assert_eq!(hit.hit().id, "a");
    assert_eq!(hit.hit().score, 2000);
    assert_eq!(state, before);
    state.accept(hit).unwrap();
    // The best suppressed record must not hide a lower eligible match.
    assert_eq!(
        preview(&records, &q, 1, &state).unwrap().unwrap().hit().id,
        "b"
    );
    assert_eq!(state.len(), 1);
}

#[test]
fn cooldown_suppresses_until_exact_boundary() {
    let records = vec![record("a", "door")];
    let q = query("door");
    let mut state = CooldownState::new(1, 10).unwrap();
    state
        .accept(preview(&records, &q, 5, &state).unwrap().unwrap())
        .unwrap();
    assert_eq!(preview(&records, &q, 5, &state).unwrap(), None);
    assert_eq!(preview(&records, &q, 14, &state).unwrap(), None);
    assert!(preview(&records, &q, 15, &state).unwrap().is_some());
    state
        .accept(preview(&records, &q, 15, &state).unwrap().unwrap())
        .unwrap();
    assert_eq!(preview(&records, &q, 24, &state).unwrap(), None);
    assert!(preview(&records, &q, 25, &state).unwrap().is_some());
    // No addition/overflow at the clock's upper bound.
    let mut state = CooldownState::new(1, u64::MAX).unwrap();
    state
        .accept(preview(&records, &q, 0, &state).unwrap().unwrap())
        .unwrap();
    assert!(preview(&records, &q, u64::MAX, &state).unwrap().is_some());
    let mut state = CooldownState::new(1, 0).unwrap();
    state
        .accept(preview(&records, &q, u64::MAX, &state).unwrap().unwrap())
        .unwrap();
    assert!(preview(&records, &q, u64::MAX, &state).unwrap().is_some());
}

#[test]
fn rejected_preview_does_not_consume_cooldown() {
    let records = vec![record("a", "door")];
    let q = query("door");
    let state = CooldownState::new(1, 10).unwrap();
    let before = state.clone();
    let rejected = preview(&records, &q, 100, &state).unwrap().unwrap();
    drop(rejected); // Caller declines to include it in planning.
    assert_eq!(state, before);
    assert!(preview(&records, &q, 1, &state).unwrap().is_some());
    assert!(state.is_empty());
}

#[test]
fn no_match_yields_none() {
    let records = vec![record("a", "door")];
    let state = CooldownState::new(0, 10).unwrap();
    let before = state.clone();
    assert_eq!(preview(&records, &query("rain"), 1, &state), Ok(None));
    assert_eq!(preview(&[], &query("door"), 1, &state), Ok(None));
    assert_eq!(preview(&records, &query(""), 1, &state), Ok(None));
    assert_eq!(state, before);
}

#[test]
fn backwards_time_and_capacity_refuse_atomically() {
    let records = vec![record("a", "door"), record("b", "rain")];
    let original = records.clone();
    let mut state = CooldownState::new(1, 10).unwrap();
    let old = preview(&records, &query("rain"), 5, &state)
        .unwrap()
        .unwrap();
    state
        .accept(
            preview(&records, &query("door"), 5, &state)
                .unwrap()
                .unwrap(),
        )
        .unwrap();
    let before = state.clone();
    assert_eq!(
        preview(&records, &query("door"), 4, &state),
        Err(Error::ClockRegressed)
    );
    assert_eq!(
        preview(&records, &query("rain"), 6, &state),
        Err(Error::Capacity)
    );
    assert_eq!(state.accept(old), Err(Error::StalePreview));
    assert_eq!(state, before);
    assert_eq!(records, original);
    assert_eq!(
        CooldownState::new(recall_selection::MAX_RECORDS + 1, 0),
        Err(Error::Capacity)
    );
    assert!(CooldownState::new(recall_selection::MAX_RECORDS, 0).is_ok());
    // Existing IDs can be refreshed at full capacity; no silent eviction.
    state
        .accept(
            preview(&records, &query("door"), 15, &state)
                .unwrap()
                .unwrap(),
        )
        .unwrap();
    assert_eq!(state.len(), 1);
}

#[test]
fn deterministic_ties_and_offline_replay() {
    let records = vec![record("z", "door"), record("a", "door")];
    let q = query("door");
    let run = |records: &[RecallRecord]| {
        let mut state = CooldownState::new(2, 10).unwrap();
        let mut decisions = vec![];
        for now in [0, 1, 2, 10, 11] {
            let selected = preview(records, &q, now, &state).unwrap();
            decisions.push(selected.as_ref().map(|p| p.hit().clone()));
            if let Some(p) = selected {
                state.accept(p).unwrap();
            }
        }
        (decisions, state)
    };
    let replay = run(&records);
    let mut reversed = records.clone();
    reversed.reverse();
    assert_eq!(run(&reversed), replay);
    assert_eq!(
        replay
            .0
            .iter()
            .map(|h| h.as_ref().map(|h| h.id.as_str()))
            .collect::<Vec<_>>(),
        vec![Some("a"), Some("z"), None, Some("a"), Some("z")]
    );
    // Unpinned fading/weights/tags still use the public scorer, not a new ranker.
    let mut fading = record("fading", "door");
    fading.pinned = false;
    fading.tags = vec!["promise".into()];
    let mut q = query("door");
    q.tags = vec!["promise".into()];
    q.limit = 1;
    let records = vec![fading];
    let expected = recall_selection::select_recall(&records, &q, DAY_MS)
        .unwrap()
        .pop();
    let actual = preview(&records, &q, DAY_MS, &CooldownState::new(1, 10).unwrap()).unwrap();
    assert_eq!(actual.map(|p| p.hit().clone()), expected);
}

#[test]
fn all_inputs_validate_even_when_suppressed_or_unmatched() {
    let mut records = vec![record("a", "door")];
    let q = query("door");
    let mut state = CooldownState::new(1, 10).unwrap();
    state
        .accept(preview(&records, &q, 1, &state).unwrap().unwrap())
        .unwrap();
    let before = state.clone();
    records[0].weight_permille = 0;
    assert_eq!(
        preview(&records, &query("rain"), 2, &state),
        Err(Error::Recall(recall_selection::Error::InvalidWeight))
    );
    records[0].weight_permille = 1000;
    records[0].last_used_ms = 3;
    assert_eq!(
        preview(&records, &q, 2, &state),
        Err(Error::Recall(recall_selection::Error::ClockRegressed))
    );
    records[0].last_used_ms = 0;
    let mut q = q;
    q.text = "a".repeat(recall_selection::MAX_QUERY_BYTES + 1);
    assert_eq!(
        preview(&records, &q, 2, &state),
        Err(Error::Recall(recall_selection::Error::Limit("query")))
    );
    q.text = "door".into();
    q.limit = recall_selection::MAX_HITS + 1;
    assert_eq!(
        preview(&records, &q, 2, &state),
        Err(Error::Recall(recall_selection::Error::Limit("output")))
    );
    assert_eq!(state, before);
}

// Exercise the actual executable consumer as well as the public helper.
#[path = "../examples/unbidden_recall.rs"]
mod consumer;
#[test]
fn caller_planning_context_integration() {
    consumer::main().unwrap();
}
