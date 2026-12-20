use coglet_guest_rust::last_seen::{
    Diff, Error, LastSeenRow, LastSeenTable, MAX_BATCH, MAX_ID_BYTES, MAX_LAST_SEEN,
    MAX_OUTPUT_BYTES, MAX_STATE_BYTES, Observation, OutputLimits, ReaderDiff,
};

fn diff(thing: &str, was: &str, now: Option<&str>) -> Option<Diff> {
    Some(Diff {
        thing: thing.into(),
        was: was.into(),
        now: now.map(String::from),
    })
}

// Fixed vectors pin Surface Rust contract at 7bea8b7d, not a dependency on
// host Surface code. Explicit sequences include silent observations and gaps.
#[test]
fn surface_vectors_first_unchanged_changed_disappeared_reappeared() {
    let vectors = [
        (0, None, None),
        (2, Some("full"), None),
        (3, Some("full"), None),
        (4, Some(""), diff("chest", "full", Some(""))),
        (5, Some(""), None),
        (8, None, diff("chest", "", None)),
        (9, None, None),
        (10, Some("back"), None),
        (11, Some("back"), None),
    ];
    let mut table = LastSeenTable::default();
    assert!(table.is_empty());
    assert_eq!(table.sequence(), None);
    for (seq, now, expected) in vectors {
        assert_eq!(table.look("alice", "chest", now, seq), Ok(expected));
        assert_eq!(table.sequence(), Some(seq));
    }
    assert_eq!(
        table.snapshot(),
        vec![LastSeenRow {
            reader: "alice".into(),
            thing: "chest".into(),
            state: "back".into(),
            sequence: 11,
        }]
    );
    let mut detached = table.snapshot();
    detached[0].state.clear();
    assert_eq!(table.snapshot()[0].state, "back");
}

#[test]
fn exact_identities_reader_separation_and_sorted_snapshot() {
    let mut t = LastSeenTable::default();
    let keys = [
        ("z", "x"),
        ("a", "x"),
        ("a", "é"),
        ("a", "e\u{301}"),
        ("A", "x"),
    ];
    for (i, (r, e)) in keys.iter().enumerate() {
        assert_eq!(t.look(r, e, Some("old"), i as u64), Ok(None));
    }
    assert_eq!(
        t.look("z", "x", Some("new"), 5),
        Ok(diff("x", "old", Some("new")))
    );
    assert_eq!(t.look("a", "x", Some("old"), 6), Ok(None));
    assert_eq!(t.look("a", "é", None, 7), Ok(diff("é", "old", None)));
    let rows = t.snapshot();
    let keys: Vec<_> = rows
        .iter()
        .map(|r| (r.reader.as_str(), r.thing.as_str()))
        .collect();
    assert_eq!(
        keys,
        [("A", "x"), ("a", "e\u{301}"), ("a", "x"), ("z", "x")]
    );
}

fn refused(t: &mut LastSeenTable, r: &str, e: &str, s: Option<&str>, seq: u64, err: Error) {
    let before = t.clone();
    assert_eq!(t.look(r, e, s, seq), Err(err));
    assert_eq!(*t, before);
}

#[test]
fn inclusive_text_limits_and_surface_error_precedence() {
    let mut t = LastSeenTable::default();
    let id = "é".repeat(MAX_ID_BYTES / 2);
    let state = "é".repeat(MAX_STATE_BYTES / 2);
    assert_eq!(t.look(&id, &id, Some(&state), 0), Ok(None));
    refused(
        &mut t,
        &(id.clone() + "x"),
        &id,
        Some(""),
        1,
        Error::InvalidReader,
    );
    refused(
        &mut t,
        &id,
        &(id.clone() + "x"),
        Some(""),
        1,
        Error::InvalidThing,
    );
    refused(
        &mut t,
        &id,
        &id,
        Some(&(state.clone() + "x")),
        1,
        Error::StateTooLarge,
    );
    for invalid in ["", "x\n", "\u{7f}", "\u{85}"] {
        refused(&mut t, invalid, "x", None, 1, Error::InvalidReader);
        refused(&mut t, "r", invalid, None, 1, Error::InvalidThing);
    }
    // Invalid ID/state errors precede stale time; text is not sanitized.
    refused(
        &mut t,
        "",
        "",
        Some(&(state.clone() + "x")),
        0,
        Error::InvalidReader,
    );
    refused(
        &mut t,
        "r",
        "",
        Some(&(state.clone() + "x")),
        0,
        Error::InvalidThing,
    );
    refused(
        &mut t,
        "r",
        "x",
        Some(&(state.clone() + "x")),
        0,
        Error::StateTooLarge,
    );
    assert_eq!(
        t.look(&id, &id, Some("\0\n"), 1),
        Ok(diff(&id, &state, Some("\0\n")))
    );
}

#[test]
fn capacity_is_global_but_existing_changes_and_absence_work_at_max() {
    let mut t = LastSeenTable::default();
    for i in 0..MAX_LAST_SEEN {
        assert_eq!(t.look("r", &i.to_string(), Some("a"), i as u64), Ok(None));
    }
    let n = MAX_LAST_SEEN as u64;
    refused(&mut t, "new", "0", Some("b"), n, Error::Capacity);
    refused(&mut t, "r", "new", Some("b"), n, Error::Capacity);
    assert_eq!(t.look("r", "unknown", None, n), Ok(None));
    assert_eq!(
        t.look("r", "0", Some("b"), n + 1),
        Ok(diff("0", "a", Some("b")))
    );
    assert_eq!(t.look("r", "0", None, n + 2), Ok(diff("0", "b", None)));
    assert_eq!(t.look("new", "0", Some(""), n + 3), Ok(None));
    assert_eq!(t.len(), MAX_LAST_SEEN);
}

#[test]
fn backwards_equal_and_exhausted_time_are_atomic_even_after_removal() {
    let mut t = LastSeenTable::default();
    t.look("r", "x", Some("a"), 10).unwrap();
    refused(&mut t, "r", "x", Some("b"), 10, Error::StaleSequence);
    refused(&mut t, "r", "x", None, 9, Error::StaleSequence);
    t.look("r", "x", None, 11).unwrap();
    refused(&mut t, "other", "x", None, 11, Error::StaleSequence);
    assert_eq!(t.look("r", "x", None, u64::MAX), Ok(None));
    refused(&mut t, "r", "x", Some("a"), u64::MAX, Error::StaleSequence);
    refused(&mut t, "r", "x", None, 0, Error::StaleSequence);
}

fn obs<'a>(r: &'a str, e: &'a str, s: Option<&'a str>, n: u64) -> Observation<'a> {
    Observation {
        reader: r,
        thing: e,
        now: s,
        sequence: n,
    }
}
fn batch_refused(t: &mut LastSeenTable, input: &[Observation<'_>], limits: OutputLimits, e: Error) {
    let before = t.clone();
    assert_eq!(t.observe_batch(input, limits), Err(e));
    assert_eq!(*t, before);
}

#[test]
fn batches_refuse_duplicates_invalid_late_inputs_and_overflow_atomically() {
    let mut t = LastSeenTable::default();
    t.look("r", "x", Some("a"), 0).unwrap();
    batch_refused(
        &mut t,
        &[obs("r", "x", Some("b"), 1), obs("r", "x", None, 2)],
        OutputLimits::default(),
        Error::DuplicateId,
    );
    batch_refused(
        &mut t,
        &[obs("r", "x", Some("b"), 1), obs("", "y", None, 2)],
        OutputLimits::default(),
        Error::InvalidReader,
    );
    batch_refused(
        &mut t,
        &[obs("r", "x", None, 1), obs("b", "y", None, 0)],
        OutputLimits::default(),
        Error::StaleSequence,
    );
    batch_refused(
        &mut t,
        &[obs("r", "x", None, u64::MAX), obs("b", "y", None, 0)],
        OutputLimits::default(),
        Error::StaleSequence,
    );
    for limits in [
        OutputLimits {
            diffs: usize::MAX,
            text_bytes: 0,
        },
        OutputLimits {
            diffs: 0,
            text_bytes: usize::MAX,
        },
    ] {
        batch_refused(&mut t, &[], limits, Error::OutputTooLarge);
    }
    let ids: Vec<_> = (0..=MAX_BATCH).map(|i| i.to_string()).collect();
    let inputs: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(i, e)| obs("r", e, None, i as u64 + 1))
        .collect();
    batch_refused(
        &mut t,
        &inputs,
        OutputLimits::default(),
        Error::BatchTooLarge,
    );
    assert!(
        t.observe_batch(&inputs[..MAX_BATCH], OutputLimits::default())
            .unwrap()
            .len()
            <= MAX_BATCH
    );
    let before = t.clone();
    assert_eq!(
        t.observe_batch(
            &[],
            OutputLimits {
                diffs: 0,
                text_bytes: 0
            }
        ),
        Ok(vec![])
    );
    assert_eq!(t, before);
}

#[test]
fn output_exact_max_and_one_over_refuse_without_consuming_state_or_time() {
    let mut t = LastSeenTable::default();
    let reader = "r".repeat(MAX_ID_BYTES);
    let ids: Vec<_> = (0..MAX_BATCH).map(|i| format!("{i:0128}")).collect();
    let old = "a".repeat(MAX_STATE_BYTES);
    let new = "b".repeat(MAX_STATE_BYTES);
    for (i, id) in ids.iter().enumerate() {
        t.look(&reader, id, Some(&old), i as u64).unwrap();
    }
    let inputs: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| obs(&reader, id, Some(&new), (MAX_BATCH + i) as u64))
        .collect();
    for limits in [
        OutputLimits {
            diffs: MAX_BATCH - 1,
            text_bytes: MAX_OUTPUT_BYTES,
        },
        OutputLimits {
            diffs: MAX_BATCH,
            text_bytes: MAX_OUTPUT_BYTES - 1,
        },
    ] {
        batch_refused(&mut t, &inputs, limits, Error::OutputTooLarge);
    }
    let result = t.observe_batch(&inputs, OutputLimits::default()).unwrap();
    assert_eq!(result.len(), MAX_BATCH);
    let bytes: usize = result
        .iter()
        .map(|d| {
            d.reader.len()
                + d.diff.thing.len()
                + d.diff.was.len()
                + d.diff.now.as_ref().unwrap().len()
        })
        .sum();
    assert_eq!(bytes, MAX_OUTPUT_BYTES);
}

#[test]
fn recorded_offline_replay_pins_outputs_and_final_rows() {
    // Recorded caller data only. No Host, event source lookup, files or provider.
    let recorded = [
        vec![
            obs("z", "chest", Some("full"), 4),
            obs("a", "chest", Some("empty"), 8),
        ],
        vec![
            obs("z", "chest", Some("empty"), 9),
            obs("a", "chest", Some("empty"), 10),
        ],
        vec![obs("z", "chest", None, 11)],
        vec![obs("z", "chest", None, 12), obs("a", "other", Some(""), 14)],
        vec![obs("z", "chest", Some("back"), 20)],
    ];
    let expected = vec![
        vec![],
        vec![ReaderDiff {
            reader: "z".into(),
            diff: diff("chest", "full", Some("empty")).unwrap(),
        }],
        vec![ReaderDiff {
            reader: "z".into(),
            diff: diff("chest", "empty", None).unwrap(),
        }],
        vec![],
        vec![],
    ];
    let replay = || {
        let mut t = LastSeenTable::default();
        let output: Vec<_> = recorded
            .iter()
            .map(|batch| t.observe_batch(batch, OutputLimits::default()).unwrap())
            .collect();
        (t, output)
    };
    let (t, output) = replay();
    assert_eq!(output, expected);
    assert_eq!(replay(), (t.clone(), output));
    assert_eq!(
        t.snapshot(),
        vec![
            LastSeenRow {
                reader: "a".into(),
                thing: "chest".into(),
                state: "empty".into(),
                sequence: 10
            },
            LastSeenRow {
                reader: "a".into(),
                thing: "other".into(),
                state: "".into(),
                sequence: 14
            },
            LastSeenRow {
                reader: "z".into(),
                thing: "chest".into(),
                state: "back".into(),
                sequence: 20
            },
        ]
    );
}
