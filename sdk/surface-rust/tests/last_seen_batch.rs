use coglet_surface_rust::last_seen::{
    BatchError, Error, LastSeenTable, Observation, OutputLimits, ReaderDiff, MAX_ID_BYTES,
    MAX_LAST_SEEN, MAX_LAST_SEEN_BATCH, MAX_LAST_SEEN_OUTPUT_BYTES, MAX_STATE_BYTES,
};

fn obs<'a>(
    reader: &'a str,
    thing: &'a str,
    now: Option<&'a str>,
    sequence: u64,
) -> Observation<'a> {
    Observation {
        reader,
        thing,
        now,
        sequence,
    }
}

fn refused(
    table: &mut LastSeenTable,
    inputs: &[Observation<'_>],
    limits: OutputLimits,
    error: BatchError,
) {
    let before = table.clone();
    assert_eq!(table.observe_batch(inputs, limits), Err(error));
    assert_eq!(*table, before, "refusal changed rows or sequence");
}

#[test]
fn batch_matches_sequential() {
    let mut batch = LastSeenTable::default();
    assert!(batch
        .observe_batch(&[], OutputLimits::default())
        .unwrap()
        .is_empty());
    assert_eq!(batch.sequence(), None);
    let mut sequential = batch.clone();
    for inputs in [
        vec![
            obs("z", "chest", Some("full"), 0),
            obs("a", "chest", Some(""), 1),
            obs("a", "omitted", Some("kept"), 2),
        ],
        vec![
            obs("z", "chest", Some("empty"), 3),
            obs("a", "unknown", None, 4),
            obs("a", "chest", None, 5),
        ],
        vec![
            obs("a", "chest", Some("new baseline"), 6),
            obs("z", "chest", Some("empty"), 7),
        ],
    ] {
        let expected: Vec<_> = inputs
            .iter()
            .filter_map(|o| {
                sequential
                    .look(o.reader, o.thing, o.now, o.sequence)
                    .unwrap()
                    .map(|diff| ReaderDiff {
                        reader: o.reader.into(),
                        diff,
                    })
            })
            .collect();
        let output = batch
            .observe_batch(&inputs, OutputLimits::default())
            .unwrap();
        assert_eq!(output, expected);
        assert_eq!(batch, sequential);
    }
    assert!(batch
        .snapshot()
        .iter()
        .any(|row| row.thing == "omitted" && row.state == "kept"));
    // Deterministic input order, not map order, for emitted changes.
    let inputs = [obs("z", "chest", None, 8), obs("a", "chest", Some(""), 9)];
    let mut output = batch
        .observe_batch(&inputs, OutputLimits::default())
        .unwrap();
    assert_eq!(
        output.iter().map(|d| d.reader.as_str()).collect::<Vec<_>>(),
        ["z", "a"]
    );
    assert_eq!(output[1].diff.now.as_deref(), Some(""));
    output[1].diff.now.as_mut().unwrap().push_str("detached");
    assert_eq!(
        batch
            .snapshot()
            .iter()
            .find(|r| r.thing == "chest")
            .unwrap()
            .state,
        ""
    );
}

#[test]
fn late_refusal_preserves_rows_and_sequence() {
    let mut table = LastSeenTable::default();
    table.look("r", "x", Some("old"), 0).unwrap();
    let oversized = "x".repeat(MAX_STATE_BYTES + 1);
    let long_id = "é".repeat(MAX_ID_BYTES / 2 + 1);
    for (bad, error) in [
        (obs("", "y", Some(""), 2), Error::InvalidReader),
        (obs("r\u{85}", "y", None, 2), Error::InvalidReader),
        (obs(&long_id, "y", None, 2), Error::InvalidReader),
        (obs("r", "", Some(""), 2), Error::InvalidThing),
        (obs("r", "\n", None, 2), Error::InvalidThing),
        (obs("r", &long_id, None, 2), Error::InvalidThing),
        (obs("r", "y", Some(&oversized), 2), Error::StateTooLarge),
        (obs("other", "y", None, 1), Error::StaleSequence),
        (obs("other", "y", None, 0), Error::StaleSequence),
    ] {
        refused(
            &mut table,
            &[obs("r", "x", Some("changed"), 1), bad],
            OutputLimits::default(),
            BatchError::Observation(error),
        );
    }
    assert!(
        table
            .observe_batch(&[obs("r", "x", None, 1)], OutputLimits::default())
            .unwrap()
            .len()
            == 1
    );
    assert_eq!(table.sequence(), Some(1));
}

#[test]
fn output_refusal_is_atomic() {
    let mut table = LastSeenTable::default();
    table.look("é", "箱", Some("α"), 0).unwrap();
    table.look("r", "x", Some(""), 1).unwrap();
    let inputs = [obs("é", "箱", Some("β"), 2), obs("r", "x", None, 3)];
    // UTF-8 bytes: 2 + 3 + 2 + 2, then 1 + 1 + 0 + 0 = 11.
    refused(
        &mut table,
        &inputs,
        OutputLimits {
            diffs: 2,
            text_bytes: 10,
        },
        BatchError::OutputLimit,
    );
    refused(
        &mut table,
        &inputs,
        OutputLimits {
            diffs: 1,
            text_bytes: 11,
        },
        BatchError::OutputLimit,
    );
    refused(
        &mut table,
        &inputs,
        OutputLimits {
            diffs: 0,
            text_bytes: 0,
        },
        BatchError::OutputLimit,
    );
    for limits in [
        OutputLimits {
            diffs: MAX_LAST_SEEN_BATCH + 1,
            text_bytes: 0,
        },
        OutputLimits {
            diffs: 0,
            text_bytes: MAX_LAST_SEEN_OUTPUT_BYTES + 1,
        },
    ] {
        refused(&mut table, &[], limits, BatchError::InvalidOutputLimits);
    }
    let output = table
        .observe_batch(
            &inputs,
            OutputLimits {
                diffs: 2,
                text_bytes: 11,
            },
        )
        .unwrap();
    assert_eq!(output.len(), 2);
    assert_eq!(output[1].diff.was, "");
    assert_eq!(output[1].diff.now, None);
    assert!(table
        .observe_batch(
            &[obs("r", "unknown", None, 4)],
            OutputLimits {
                diffs: 0,
                text_bytes: 0
            }
        )
        .unwrap()
        .is_empty());
}

#[test]
fn duplicate_pairs_and_reader_isolation() {
    let mut table = LastSeenTable::default();
    refused(
        &mut table,
        &[obs("r", "x", Some("a"), 0), obs("r", "x", None, 1)],
        OutputLimits::default(),
        BatchError::DuplicatePair,
    );
    let inputs = [
        obs("r", "x", Some("a"), 0),
        obs("R", "x", Some("b"), 1),
        obs("é", "x", Some("c"), 2),
        obs("e\u{301}", "x", Some("d"), 3),
        obs("r ", "x", Some("e"), 4),
    ];
    assert!(table
        .observe_batch(&inputs, OutputLimits::default())
        .unwrap()
        .is_empty());
    assert_eq!(table.len(), 5);
    let changes = [obs("r", "x", None, 5), obs("R", "x", Some("a"), 6)];
    let output = table
        .observe_batch(&changes, OutputLimits::default())
        .unwrap();
    assert_eq!(output[0].reader, "r");
    assert_eq!(output[0].diff.was, "a");
    assert_eq!(output[1].reader, "R");
    assert_eq!(output[1].diff.was, "b");
    assert_eq!(table.len(), 4);
}

#[test]
fn disappearance_capacity_and_terminal_sequence() {
    let mut table = LastSeenTable::default();
    for i in 0..MAX_LAST_SEEN {
        table.look("r", &i.to_string(), Some(""), i as u64).unwrap();
    }
    let next = MAX_LAST_SEEN as u64;
    refused(
        &mut table,
        &[
            obs("r", "0", Some("changed"), next),
            obs("r", "overflow", Some(""), next + 1),
        ],
        OutputLimits::default(),
        BatchError::Observation(Error::Capacity),
    );
    // Insertion before removal still exceeds capacity, even if final size fits.
    refused(
        &mut table,
        &[
            obs("r", "new", Some(""), next),
            obs("r", "0", None, next + 1),
        ],
        OutputLimits::default(),
        BatchError::Observation(Error::Capacity),
    );
    let output = table
        .observe_batch(
            &[
                obs("r", "0", None, next),
                obs("r", "new", Some(""), next + 1),
            ],
            OutputLimits::default(),
        )
        .unwrap();
    assert_eq!(output.len(), 1);
    assert_eq!(table.len(), MAX_LAST_SEEN);
    table
        .observe_batch(
            &[obs("r", "missing", None, u64::MAX)],
            OutputLimits::default(),
        )
        .unwrap();
    assert_eq!(table.sequence(), Some(u64::MAX));
    assert!(table
        .observe_batch(&[], OutputLimits::default())
        .unwrap()
        .is_empty());
    for seq in [0, u64::MAX] {
        refused(
            &mut table,
            &[obs("r", "new", None, seq)],
            OutputLimits::default(),
            BatchError::Observation(Error::StaleSequence),
        );
    }
    let mut fresh = LastSeenTable::default();
    refused(
        &mut fresh,
        &[obs("r", "x", Some(""), u64::MAX), obs("r", "y", None, 0)],
        OutputLimits::default(),
        BatchError::Observation(Error::StaleSequence),
    );
    fresh
        .observe_batch(&[obs("r", "x", None, 0)], OutputLimits::default())
        .unwrap();
    assert_eq!(fresh.sequence(), Some(0));
}

#[test]
fn exact_batch_and_text_bounds() {
    let names: Vec<_> = (0..MAX_LAST_SEEN_BATCH)
        .map(|i| format!("{i:0width$}", width = MAX_ID_BYTES))
        .collect();
    let reader = "é".repeat(MAX_ID_BYTES / 2);
    let state = "é".repeat(MAX_STATE_BYTES / 2);
    let other = "ß".repeat(MAX_STATE_BYTES / 2);
    let baseline: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, name)| obs(&reader, name, Some(&state), i as u64))
        .collect();
    let mut table = LastSeenTable::default();
    table
        .observe_batch(
            &baseline,
            OutputLimits {
                diffs: 0,
                text_bytes: 0,
            },
        )
        .unwrap();
    let changes: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            obs(
                &reader,
                name,
                Some(&other),
                (i + MAX_LAST_SEEN_BATCH) as u64,
            )
        })
        .collect();
    refused(
        &mut table,
        &changes,
        OutputLimits {
            diffs: MAX_LAST_SEEN_BATCH,
            text_bytes: MAX_LAST_SEEN_OUTPUT_BYTES - 1,
        },
        BatchError::OutputLimit,
    );
    assert_eq!(
        table
            .observe_batch(&changes, OutputLimits::default())
            .unwrap()
            .len(),
        MAX_LAST_SEEN_BATCH
    );
    let oversized = vec![obs("r", "x", None, 0); MAX_LAST_SEEN_BATCH + 1];
    refused(
        &mut table,
        &oversized,
        OutputLimits::default(),
        BatchError::BatchTooLarge,
    );
}
