use coglet_surface_rust::retention_decay::*;

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-12, "{actual} != {expected}");
}

fn insert(t: &mut RetentionTable, id: &str) {
    t.insert(id, "Exact \"text\"\n雪", Kind::Episode, 1.0, 0.0, false)
        .unwrap();
}

#[test]
fn formula_reference_points_and_initial_stabilities() {
    close(retention(0.0, 0.0, 1.0, false).unwrap(), 1.0);
    close(
        retention(81.0 / 19.0, 0.0, 1.0, false).unwrap(),
        1.0 / 2.0_f64.sqrt(),
    );
    close(
        retention(10.0, 0.0, 1.0, false).unwrap(),
        (81.0_f64 / 271.0).sqrt(),
    );
    let mut t = RetentionTable::new(2).unwrap();
    t.insert("e", "episode", Kind::Episode, 2.0, 3.0, false)
        .unwrap();
    t.insert("f", "fact", Kind::Fact, 2.0, 3.0, false).unwrap();
    assert_eq!(t.get("e").unwrap().stability, 2.0);
    assert_eq!(t.get("f").unwrap().stability, 8.0);
    assert!(t.retention("f", 13.0).unwrap() > t.retention("e", 13.0).unwrap());
}

#[test]
fn explicit_repeated_use_improves_retention_without_rewriting_text() {
    let mut t = RetentionTable::new(1).unwrap();
    insert(&mut t, "e");
    let original = t.clone();
    let r = t.retention("e", 7.0).unwrap();
    assert_eq!(t, original); // reads are not use
    t.record_use("e", 7.0).unwrap();
    close(t.get("e").unwrap().stability, 1.0 + 15.0 * (1.0 - r));
    let once = t.retention("e", 14.0).unwrap();
    assert!(once > r);
    let prior = t.clone();
    t.record_use("e", 7.0).unwrap();
    assert_eq!(t, prior); // equal-time use does not compound
    t.record_use("e", 14.0).unwrap();
    assert!(t.retention("e", 21.0).unwrap() > once);
    assert_eq!(t.get("e").unwrap().text, original.get("e").unwrap().text);
}

#[test]
fn pinned_is_protected_but_still_validated() {
    let mut t = RetentionTable::new(2).unwrap();
    t.insert("pin", "promise", Kind::Episode, 1.0, 0.0, true)
        .unwrap();
    insert(&mut t, "faded");
    assert_eq!(t.retention("pin", f64::MAX), Ok(1.0));
    t.record_use("pin", 1000.0).unwrap();
    assert_eq!(t.get("pin").unwrap().stability, 1.0);
    assert_eq!(t.sweep(1000.0, None, 2).unwrap().ids, vec!["faded"]);
    assert_eq!(t.retention("pin", 999.0), Err(Error::TimeReversed));
    assert_eq!(retention(f64::NAN, 0.0, 1.0, true), Err(Error::InvalidTime));
    assert_eq!(
        retention(1.0, 0.0, f64::INFINITY, true),
        Err(Error::InvalidStability)
    );
}

#[test]
fn exact_threshold_is_not_swept_and_sweep_never_deletes() {
    // Use the rounded inverse of the coefficient so the evaluated base is 16.
    let threshold = 15.0 / (19.0 / 81.0);
    assert_eq!(retention(threshold, 0.0, 1.0, false), Ok(0.25));
    let mut t = RetentionTable::new(1).unwrap();
    insert(&mut t, "x");
    let before = t.clone();
    assert!(t.sweep(threshold, None, 1).unwrap().ids.is_empty());
    assert_eq!(t.sweep(threshold + 1e-9, None, 1).unwrap().ids, vec!["x"]);
    assert_eq!(t, before);
}

#[test]
fn bounded_pages_examine_rows_not_just_matches_in_id_order() {
    let mut t = RetentionTable::new(4).unwrap();
    for id in ["d", "b", "a", "c"] {
        t.insert(id, id, Kind::Episode, 1.0, 0.0, id == "b")
            .unwrap();
    }
    let p1 = t.sweep(1000.0, None, 2).unwrap();
    assert_eq!(
        p1,
        SweepPage {
            ids: vec!["a".into()],
            next_after: Some("b".into()),
            examined: 2
        }
    );
    let p2 = t.sweep(1000.0, p1.next_after.as_deref(), 2).unwrap();
    assert_eq!(
        p2,
        SweepPage {
            ids: vec!["c".into(), "d".into()],
            next_after: None,
            examined: 2
        }
    );
    assert_eq!(t.sweep(1000.0, Some("bb"), 1).unwrap().ids, vec!["c"]);
    assert_eq!(t.sweep(1000.0, Some("z"), 1).unwrap().examined, 0);
    assert_eq!(t.len(), 4);
}

#[test]
fn capacity_duplicate_and_byte_bounds_are_inclusive_and_atomic() {
    assert_eq!(RetentionTable::new(0), Err(Error::InvalidCapacity));
    assert_eq!(
        RetentionTable::new(MAX_RECORDS + 1),
        Err(Error::InvalidCapacity)
    );
    let mut t = RetentionTable::new(MAX_RECORDS).unwrap();
    let id = "x".repeat(MAX_ID_BYTES);
    let text = "雪".repeat(MAX_TEXT_BYTES / 3) + &"x".repeat(MAX_TEXT_BYTES % 3);
    t.insert(&id, &text, Kind::Fact, 1.0, 0.0, false).unwrap();
    for n in 1..MAX_RECORDS {
        insert(&mut t, &format!("{n:04}"));
    }
    assert_eq!(t.len(), MAX_RECORDS);
    let before = t.clone();
    assert_eq!(
        t.insert(&id, "replacement", Kind::Fact, 1.0, 0.0, false),
        Err(Error::DuplicateId)
    );
    assert_eq!(
        t.insert("extra", "", Kind::Fact, 1.0, 0.0, false),
        Err(Error::Capacity)
    );
    assert_eq!(
        t.insert(&(id.clone() + "x"), "", Kind::Fact, 1.0, 0.0, false),
        Err(Error::InvalidId)
    );
    assert_eq!(
        t.insert("extra", &(text + "x"), Kind::Fact, 1.0, 0.0, false),
        Err(Error::TextTooLarge)
    );
    assert_eq!(t, before);
    assert_eq!(
        t.sweep(0.0, None, MAX_RECORDS).unwrap().examined,
        MAX_RECORDS
    );
}

#[test]
fn nonfinite_zero_negative_and_backward_inputs_are_atomic() {
    let mut t = RetentionTable::new(2).unwrap();
    insert(&mut t, "x");
    let before = t.clone();
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0] {
        assert_eq!(
            t.insert("new", "", Kind::Fact, 1.0, bad, false),
            Err(Error::InvalidTime)
        );
        assert_eq!(t.record_use("x", bad), Err(Error::InvalidTime));
        assert_eq!(t.sweep(bad, None, 1), Err(Error::InvalidTime));
        assert_eq!(retention(1.0, bad, 1.0, false), Err(Error::InvalidTime));
    }
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0, 0.0] {
        assert_eq!(
            t.insert("new", "", Kind::Fact, bad, 0.0, false),
            Err(Error::InvalidWeight)
        );
        assert_eq!(
            retention(1.0, 0.0, bad, false),
            Err(Error::InvalidStability)
        );
    }
    assert_eq!(t.record_use("missing", 0.0), Err(Error::UnknownId));
    assert_eq!(t.retention("missing", 0.0), Err(Error::UnknownId));
    for id in ["", "control\n"] {
        assert_eq!(
            t.insert(id, "", Kind::Fact, 1.0, 0.0, false),
            Err(Error::InvalidId)
        );
        assert_eq!(t.sweep(0.0, Some(id), 1), Err(Error::InvalidId));
    }
    for limit in [0, 3, usize::MAX] {
        assert_eq!(t.sweep(0.0, None, limit), Err(Error::InvalidSweepLimit));
    }
    assert_eq!(t, before);
    t.record_use("x", 1.0).unwrap();
    let before = t.clone();
    assert_eq!(t.record_use("x", 0.0), Err(Error::TimeReversed));
    assert_eq!(t.sweep(0.0, None, 2), Err(Error::TimeReversed));
    assert_eq!(t, before);
}

#[test]
fn arithmetic_overflow_is_refused_without_partial_changes() {
    let mut t = RetentionTable::new(3).unwrap();
    assert_eq!(
        t.insert("fact", "", Kind::Fact, f64::MAX, 0.0, false),
        Err(Error::Overflow)
    );
    assert!(t.is_empty());
    let tiny = f64::from_bits(1);
    close(
        retention(tiny, 0.0, tiny, false).unwrap(),
        (1.0 + 19.0_f64 / 81.0).sqrt().recip(),
    );
    t.insert("large", "keep", Kind::Episode, f64::MAX / 2.0, 0.0, false)
        .unwrap();
    t.insert(
        "tiny",
        "keep too",
        Kind::Episode,
        f64::from_bits(1),
        0.0,
        false,
    )
    .unwrap();
    let before = t.clone();
    assert_eq!(t.record_use("large", f64::MAX), Err(Error::Overflow));
    assert_eq!(t.record_use("tiny", 1.0), Err(Error::Overflow));
    assert_eq!(t.sweep(f64::MAX, None, 3), Err(Error::Overflow));
    assert_eq!(t, before);
    assert!(
        retention(f64::MAX, 0.0, f64::MAX, false)
            .unwrap()
            .is_finite()
    );
}

#[test]
fn replay_and_insertion_order_are_deterministic() {
    fn replay(order: &[&str]) -> RetentionTable {
        let mut t = RetentionTable::new(3).unwrap();
        for id in order {
            insert(&mut t, id);
        }
        for day in [7.0, 14.0, 21.0] {
            t.record_use("b", day).unwrap();
        }
        t
    }
    let a = replay(&["a", "b", "c"]);
    let b = replay(&["c", "a", "b"]);
    assert_eq!(a.snapshot(), b.snapshot());
    assert_eq!(a.sweep(1000.0, None, 3), b.sweep(1000.0, None, 3));
    assert_eq!(
        a.snapshot()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "b", "c"]
    );
}
