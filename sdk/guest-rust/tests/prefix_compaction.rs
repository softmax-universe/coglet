use coglet_guest_rust::prefix_compaction as p;

fn controller() -> p::Controller {
    p::Controller::new("older|tail", 5, 10, 100, 9000).unwrap()
}
fn summary(c: &p::Controller, text: &str) -> p::Summary {
    p::Summary {
        binding: c.binding(),
        text: text.into(),
    }
}
fn occ(used: u64, capacity: u64) -> p::Occupancy {
    p::Occupancy { used, capacity }
}
fn staged() -> p::Controller {
    let mut c = controller();
    c.stage(11, summary(&c, "S")).unwrap();
    c
}

#[test]
fn warm_keeps_prefix() {
    let mut c = staged();
    let binding = c.binding();
    let job = c.snapshot().staged;
    assert_eq!(binding.input(), Ok("older"));
    for now in [11, 50, 99] {
        assert_eq!(c.observe(now, occ(89, 100)), Ok(p::Decision::Preserved));
        assert_eq!(c.prefix().as_bytes(), b"older|tail");
        assert_eq!(c.binding(), binding);
        assert_eq!(c.snapshot().staged, job);
    }
}

#[test]
fn cold_swap() {
    let mut c = staged();
    assert_eq!(c.observe(100, occ(0, 1)), Ok(p::Decision::SwapProposed));
    assert_eq!(c.prefix(), "S|tail");
    assert_eq!(c.binding().cut_bytes, 1);
    assert_eq!(c.binding().generation, 1);
    assert_eq!(c.snapshot().staged, None);
    assert_eq!(c.observe(100, occ(0, 1)), Ok(p::Decision::NeedsSummary));
    // Already expired construction and staging do not eagerly rewrite bytes.
    let mut c = p::Controller::new("old", 3, 100, 0, 9000).unwrap();
    c.stage(100, summary(&c, "new")).unwrap();
    assert_eq!(c.prefix(), "old");
    assert_eq!(c.observe(100, occ(0, 1)), Ok(p::Decision::SwapProposed));
}

#[test]
fn ceiling_swap() {
    let mut c = staged();
    c.set_expiry(100, 200).unwrap();
    assert!(c.snapshot().staged.is_some());
    assert_eq!(c.observe(100, occ(89, 100)), Ok(p::Decision::Preserved));
    assert_eq!(c.observe(100, occ(90, 100)), Ok(p::Decision::SwapProposed));
    let mut c = p::Controller::new("old", 3, 0, u64::MAX, 10000).unwrap();
    c.stage(0, summary(&c, "S")).unwrap();
    assert_eq!(
        c.observe(1, occ(u64::MAX - 1, u64::MAX)),
        Ok(p::Decision::Preserved)
    );
    assert_eq!(
        c.observe(1, occ(u64::MAX, u64::MAX)),
        Ok(p::Decision::SwapProposed)
    );
    let mut c = p::Controller::new("old", 3, 0, 10, 1).unwrap();
    assert_eq!(c.observe(0, occ(0, u64::MAX)), Ok(p::Decision::Preserved));
    assert_eq!(c.observe(0, occ(1, 10000)), Ok(p::Decision::NeedsSummary));
}

#[test]
fn stale_summary_refuses() {
    let mut c = controller();
    let old = summary(&c, "older"); // Identical bytes still advance revision.
    c.stage(10, old.clone()).unwrap();
    c.observe(100, occ(0, 1)).unwrap();
    assert_eq!(c.prefix(), "older|tail");
    assert_eq!(c.binding().generation, 1);
    let before = c.clone();
    assert_eq!(c.stage(100, old), Err(p::Error::WrongBinding));
    assert_eq!(c, before);
    let mut job = summary(&c, "S");
    job.binding.prefix = "other|tail".into();
    assert_eq!(c.stage(100, job), Err(p::Error::WrongBinding));
    let mut job = summary(&c, "S");
    job.binding.cut_bytes = 6;
    assert_eq!(c.stage(100, job), Err(p::Error::WrongBinding));
    assert_eq!(c, before);
}

#[test]
fn refusal_atomic() {
    let mut c = staged();
    let before = c.clone();
    for now in [10, 0] {
        assert_eq!(c.observe(now, occ(0, 1)), Err(p::Error::ClockRegressed));
        assert_eq!(c.set_expiry(now, 500), Err(p::Error::ClockRegressed));
        assert_eq!(
            c.stage(now, summary(&c, "S")),
            Err(p::Error::ClockRegressed)
        );
        assert_eq!(c, before);
    }
    for occupancy in [occ(0, 0), occ(2, 1)] {
        assert_eq!(
            c.observe(100, occupancy),
            Err(p::Error::Invalid("occupancy"))
        );
        assert_eq!(c, before);
    }
    assert_eq!(c.stage(100, summary(&c, "S")), Err(p::Error::AlreadyStaged));
    assert_eq!(c, before);
    for text in [
        " ".into(),
        "x".repeat(p::MAX_SUMMARY_CHARS + 1),
        "界".repeat(6000),
    ] {
        assert!(c.stage(100, summary(&c, &text)).is_err());
        assert_eq!(c, before);
    }
    let mut job = summary(&c, "S");
    job.binding.generation = 7;
    assert_eq!(c.stage(100, job), Err(p::Error::WrongBinding));
    assert_eq!(c, before);
    // Refused observations retained the job and did not advance the clock.
    assert_eq!(c.observe(11, occ(90, 100)), Ok(p::Decision::SwapProposed));
    assert_eq!(c.prefix(), "S|tail");
}

#[test]
fn replay_identical() {
    let mut c = staged();
    c.observe(50, occ(89, 100)).unwrap();
    let bytes = serde_json::to_vec(&c.snapshot()).unwrap();
    let mut replay = p::Controller::restore(serde_json::from_slice(&bytes).unwrap()).unwrap();
    assert_eq!(c, replay);
    for value in [&mut c, &mut replay] {
        value.set_expiry(51, 200).unwrap();
        assert_eq!(value.observe(99, occ(89, 100)), Ok(p::Decision::Preserved));
        assert_eq!(
            value.observe(100, occ(90, 100)),
            Ok(p::Decision::SwapProposed)
        );
        assert_eq!(value.observe(200, occ(0, 1)), Ok(p::Decision::NeedsSummary));
        value.stage(200, summary(value, "second")).unwrap();
        value.observe(200, occ(0, 1)).unwrap();
    }
    assert_eq!(c, replay);
    assert_eq!(
        serde_json::to_vec(&c.snapshot()).unwrap(),
        serde_json::to_vec(&replay.snapshot()).unwrap()
    );
    assert_eq!(c.prefix(), "second|tail");
}

#[test]
fn utf8_and_allocation_bounds() {
    for cut in [0, 1, 4, usize::MAX] {
        assert!(p::Controller::new("é!", cut, 0, 1, 9000).is_err());
        assert!(
            p::Binding {
                prefix: "é!".into(),
                cut_bytes: cut,
                generation: 0
            }
            .input()
            .is_err()
        );
    }
    for ceiling in [0, 10001, u16::MAX] {
        assert_eq!(
            p::Controller::new("x", 1, 0, 1, ceiling),
            Err(p::Error::Invalid("hard ceiling"))
        );
    }
    let mut c = p::Controller::new("é!", 2, 0, 0, 9000).unwrap();
    c.stage(0, summary(&c, "界")).unwrap();
    c.observe(0, occ(0, 1)).unwrap();
    assert_eq!(c.prefix(), "界!");
    assert_eq!(c.binding().cut_bytes, 3);
    let prefix = "x".repeat(p::MAX_PREFIX_BYTES);
    assert_eq!(
        p::Controller::new(format!("{prefix}x"), 1, 0, 1, 1),
        Err(p::Error::Limit("prefix"))
    );
    let mut c = p::Controller::new(prefix, 1, 0, 1, 1).unwrap();
    let before = c.clone();
    assert_eq!(
        c.stage(0, summary(&c, "SS")),
        Err(p::Error::Limit("compacted prefix"))
    );
    assert_eq!(c, before);
    c.stage(0, summary(&c, "S")).unwrap();
    c.observe(1, occ(0, 1)).unwrap();
    assert_eq!(c.prefix().len(), p::MAX_PREFIX_BYTES);
    // Both independent summary limits accept their exact boundary.
    for text in [
        "x".repeat(p::MAX_SUMMARY_CHARS),
        format!("{}{}", "界".repeat(5192), "x".repeat(808)),
    ] {
        let mut c = controller();
        c.stage(10, summary(&c, &text)).unwrap();
    }
}

#[test]
fn malformed_replay_and_revision_overflow_refuse() {
    let base = staged().snapshot();
    let mut bad = Vec::new();
    let mut s = base.clone();
    s.version = 2;
    bad.push(s);
    let mut s = base.clone();
    s.cut_bytes = usize::MAX;
    bad.push(s);
    let mut s = base.clone();
    s.source_cut_bytes = 0;
    bad.push(s);
    let mut s = base.clone();
    s.prefix = "other|tail".into();
    bad.push(s);
    let mut s = base.clone();
    s.source_prefix = "older|wrong".into();
    bad.push(s);
    let mut s = base.clone();
    s.hard_ceiling_bps = 0;
    bad.push(s);
    let mut s = base.clone();
    s.staged.as_mut().unwrap().binding.generation = 1;
    bad.push(s);
    let mut s = base;
    s.staged.as_mut().unwrap().text = " ".into();
    bad.push(s);
    for s in bad {
        assert!(p::Controller::restore(s).is_err());
    }
    let mut s = controller().snapshot();
    s.generation = u64::MAX;
    let mut c = p::Controller::restore(s).unwrap();
    let before = c.clone();
    assert_eq!(
        c.stage(10, summary(&c, "S")),
        Err(p::Error::Limit("generation"))
    );
    assert_eq!(c, before);
    let mut s = c.snapshot();
    s.staged = Some(summary(&c, "S"));
    assert_eq!(
        p::Controller::restore(s),
        Err(p::Error::Limit("generation"))
    );
    let mut json = serde_json::to_value(before.snapshot()).unwrap();
    json["extra"] = true.into();
    assert!(serde_json::from_value::<p::Snapshot>(json).is_err());
}
