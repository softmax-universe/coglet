use coglet_surface_rust::last_seen::{
    Diff, Error, LastSeenTable, MAX_ID_BYTES, MAX_LAST_SEEN, MAX_STATE_BYTES,
};

#[test]
fn two_readers_isolated() {
    let mut table = LastSeenTable::default();
    assert_eq!(table.look("alice", "chest", Some("full"), 0), Ok(None));
    assert_eq!(table.look("bob", "chest", Some("empty"), 1), Ok(None));
    assert_eq!(
        table.look("alice", "chest", Some("empty"), 2),
        Ok(Some(Diff {
            thing: "chest".into(),
            was: "full".into(),
            now: Some("empty".into()),
        }))
    );
    assert_eq!(table.look("bob", "chest", Some("empty"), 3), Ok(None));
    assert!(table.look("alice", "chest", None, 4).unwrap().is_some());
    assert_eq!(table.len(), 1);
    assert_eq!(table.snapshot()[0].reader, "bob");
    assert_eq!(table.look("alice", "other", Some("new"), 5), Ok(None));
    assert_eq!(table.snapshot()[1].state, "empty");
}

#[test]
fn changes_and_disappearance_once() {
    let mut table = LastSeenTable::default();
    assert_eq!(table.look("r", "x", None, 0), Ok(None));
    assert_eq!(table.look("r", "x", Some("a"), 1), Ok(None));
    assert_eq!(table.look("r", "x", Some("a"), 2), Ok(None));
    assert_eq!(table.snapshot()[0].sequence, 2);
    let change = table.look("r", "x", Some(""), 3).unwrap().unwrap();
    assert_eq!(change.was, "a");
    assert_eq!(change.now, Some(String::new()));
    assert_eq!(table.look("r", "x", Some(""), 4), Ok(None));
    assert_eq!(
        table.look("r", "x", None, 5),
        Ok(Some(Diff {
            thing: "x".into(),
            was: String::new(),
            now: None,
        }))
    );
    assert_eq!(table.look("r", "x", None, 6), Ok(None));
    assert!(table.is_empty());
    assert_eq!(table.look("r", "x", Some("reappeared"), 7), Ok(None));
    assert_eq!(table.look("r", "x", Some("reappeared"), 8), Ok(None));
    // Detached outputs cannot mutate the baseline.
    let mut rows = table.snapshot();
    rows[0].state.clear();
    assert_eq!(table.snapshot()[0].state, "reappeared");
}

#[test]
fn deterministic_replay() {
    fn replay() -> (LastSeenTable, Vec<Option<Diff>>) {
        let mut table = LastSeenTable::default();
        let inputs = [
            ("z", "b", Some("α")),
            ("a", "z", Some("zero")),
            ("z", "b", Some("β")),
            ("a", "z", None),
            ("a", "z", None),
            ("a", "z", Some("one")),
            ("z", "b", Some("β")),
            ("a", "a", Some("")),
        ];
        let changes = inputs
            .into_iter()
            .enumerate()
            .map(|(seq, (r, t, s))| table.look(r, t, s, seq as u64).unwrap())
            .collect();
        (table, changes)
    }
    let (table, changes) = replay();
    assert_eq!((table.clone(), changes.clone()), replay());
    assert_eq!(changes.iter().filter(|c| c.is_some()).count(), 2);
    let rows = table.snapshot();
    let keys: Vec<_> = rows
        .iter()
        .map(|r| (r.reader.as_str(), r.thing.as_str()))
        .collect();
    assert_eq!(keys, [("a", "a"), ("a", "z"), ("z", "b")]);
}

fn refused(
    table: &mut LastSeenTable,
    reader: &str,
    thing: &str,
    state: Option<&str>,
    seq: u64,
    error: Error,
) {
    let before = table.clone();
    assert_eq!(table.look(reader, thing, state, seq), Err(error));
    assert_eq!(*table, before);
}

#[test]
fn limits_refuse_atomically() {
    let mut table = LastSeenTable::default();
    let id = "é".repeat(MAX_ID_BYTES / 2);
    let state = "é".repeat(MAX_STATE_BYTES / 2);
    assert_eq!(table.look(&id, &id, Some(&state), 0), Ok(None));
    refused(
        &mut table,
        &format!("{id}x"),
        &id,
        Some(""),
        1,
        Error::InvalidReader,
    );
    refused(
        &mut table,
        &id,
        &format!("{id}x"),
        Some(""),
        1,
        Error::InvalidThing,
    );
    refused(
        &mut table,
        &id,
        &id,
        Some(&format!("{state}x")),
        1,
        Error::StateTooLarge,
    );
    for bad in ["", "a\n", "\u{7f}", "\u{85}"] {
        refused(&mut table, bad, "x", None, 1, Error::InvalidReader);
        refused(&mut table, "r", bad, None, 1, Error::InvalidThing);
    }
    // Exact byte limits accepted; one over refused. Refusals did not consume 1.
    assert_eq!(
        table.look(&id, &id, Some(""), 1).unwrap().unwrap().was,
        state
    );
    for i in 1..MAX_LAST_SEEN {
        assert_eq!(
            table.look("r", &i.to_string(), Some("a"), (i + 1) as u64),
            Ok(None)
        );
    }
    assert_eq!(table.len(), MAX_LAST_SEEN);
    let next = MAX_LAST_SEEN as u64 + 1;
    refused(
        &mut table,
        "new-reader",
        "x",
        Some("a"),
        next,
        Error::Capacity,
    );
    refused(
        &mut table,
        "r",
        "new-thing",
        Some("a"),
        next,
        Error::Capacity,
    );
    assert_eq!(table.look("r", "never-seen", None, next), Ok(None));
    assert!(table.look("r", "1", Some("b"), next + 1).unwrap().is_some());
    assert!(table.look("r", "1", None, next + 2).unwrap().is_some());
    assert_eq!(table.len(), MAX_LAST_SEEN - 1);
    assert_eq!(table.look("r", "new-thing", Some(""), next + 3), Ok(None));
    assert_eq!(table.len(), MAX_LAST_SEEN);
}

#[test]
fn stale_sequences_refuse_atomically_even_after_disappearance() {
    let mut table = LastSeenTable::default();
    table.look("r", "x", Some("a"), 10).unwrap();
    refused(&mut table, "r", "x", Some("b"), 10, Error::StaleSequence);
    refused(&mut table, "r", "x", None, 9, Error::StaleSequence);
    table.look("r", "x", None, 11).unwrap();
    refused(
        &mut table,
        "r",
        "x",
        Some("stale"),
        10,
        Error::StaleSequence,
    );
    refused(
        &mut table,
        "other-reader",
        "y",
        Some("a"),
        11,
        Error::StaleSequence,
    );
    assert_eq!(table.look("r", "x", None, u64::MAX), Ok(None));
    refused(
        &mut table,
        "r",
        "x",
        Some("b"),
        u64::MAX,
        Error::StaleSequence,
    );
    refused(&mut table, "r", "x", Some("b"), 0, Error::StaleSequence);
}
