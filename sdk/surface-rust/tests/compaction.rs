use coglet_surface_rust::{prefix_compaction as p, run_compaction as r};

fn batch(id: &str, cost: u32) -> r::Batch {
    r::Batch {
        run_id: id.into(),
        seq: u64::MAX,
        cost,
    }
}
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

#[test]
fn hand_checked_whole_runs_and_budget() {
    let b = [batch("a", 2), batch("a", 3), batch("b", 4), batch("c", 6)];
    assert_eq!(r::select_cut(&b, 2, 10), Ok(2));
    assert_eq!(r::select_cut(&b, 3, 15), Ok(0));
    assert_eq!(r::select_cut(&b, 3, 14), Ok(2));
    assert_eq!(r::select_cut(&b, 1, u64::MAX), Ok(3));
    assert_eq!(r::select_cut(&b, usize::MAX, 0), Ok(3));
    assert_eq!(r::select_cut(&[], 1, 0), Ok(0));
    // Newest multi-batch run is retained whole, regardless of cost.
    assert_eq!(
        r::select_cut(&[batch("a", 1), batch("b", 9), batch("b", 9)], 2, 0),
        Ok(1)
    );
    // Do not skip the expensive middle run to fit the free oldest run.
    assert_eq!(
        r::select_cut(&[batch("a", 0), batch("b", 99), batch("c", 1)], 3, 1),
        Ok(2)
    );
}

#[test]
fn selector_validates_discarded_metadata_and_limits() {
    assert_eq!(r::select_cut(&[], 0, 0), Err(r::Error::InvalidRunsKept));
    for id in ["", "bad\n", "bad\u{85}", &"é".repeat(65)] {
        assert_eq!(
            r::select_cut(&[batch(id, 0), batch("new", 1)], 1, 0),
            Err(r::Error::InvalidId)
        );
    }
    assert_eq!(r::select_cut(&[batch(&"é".repeat(64), 0)], 1, 0), Ok(0));
    assert_eq!(
        r::select_cut(&[batch("a", 0), batch("b", 0), batch("a", 0)], 1, 0),
        Err(r::Error::Interleaved)
    );
    let b = vec![batch("r", u32::MAX); r::MAX_BATCHES];
    assert_eq!(r::select_cut(&b, 1, u64::MAX), Ok(0));
    assert_eq!(
        r::select_cut(&vec![batch("r", 0); r::MAX_BATCHES + 1], 1, 0),
        Err(r::Error::BatchLimit)
    );
}

#[test]
fn selector_exact_integer_extremes() {
    let mut b = vec![batch("old", u32::MAX); 8191];
    b.push(batch("new", u32::MAX));
    let total = 8192 * u64::from(u32::MAX);
    assert_eq!(r::select_cut(&b, 2, total), Ok(0));
    assert_eq!(r::select_cut(&b, 2, total - 1), Ok(8191));
    assert_eq!(r::select_cut(&b, usize::MAX, u64::MAX), Ok(0));
}

#[test]
fn warm_prefix_expiry_and_replay() {
    let mut c = controller();
    let s = summary(&c, "S");
    assert_eq!(s.binding.input().unwrap(), "older");
    c.stage(11, s).unwrap();
    assert_eq!(c.prefix(), "older|tail");
    assert_eq!(c.observe(99, occ(89, 100)), Ok(p::Decision::Preserved));
    let json = serde_json::to_string(&c.snapshot()).unwrap();
    let mut replay = p::Controller::restore(serde_json::from_str(&json).unwrap()).unwrap();
    for value in [&mut c, &mut replay] {
        assert_eq!(value.observe(100, occ(0, 100)), Ok(p::Decision::Activated));
        assert_eq!(value.prefix(), "S|tail");
        assert_eq!(value.binding().generation, 1);
        assert_eq!(
            value.observe(100, occ(0, 100)),
            Ok(p::Decision::NeedsSummary)
        );
    }
    assert_eq!(c, replay);
    assert_eq!(p::Controller::restore(c.snapshot()).unwrap(), c);
}

#[test]
fn inclusive_ceiling_full_width_and_expiry_extension() {
    let mut c = controller();
    c.stage(10, summary(&c, "S")).unwrap();
    c.set_expiry(100, 200).unwrap();
    assert_eq!(c.observe(100, occ(89, 100)), Ok(p::Decision::Preserved));
    assert_eq!(c.observe(100, occ(90, 100)), Ok(p::Decision::Activated));
    let mut c = p::Controller::new("old", 3, 0, u64::MAX, 10000).unwrap();
    c.stage(0, summary(&c, "S")).unwrap();
    assert_eq!(
        c.observe(1, occ(u64::MAX - 1, u64::MAX)),
        Ok(p::Decision::Preserved)
    );
    assert_eq!(
        c.observe(1, occ(u64::MAX, u64::MAX)),
        Ok(p::Decision::Activated)
    );
    let mut c = p::Controller::new("old", 3, 0, 10, 1).unwrap();
    c.stage(0, summary(&c, "S")).unwrap();
    assert_eq!(c.observe(0, occ(0, u64::MAX)), Ok(p::Decision::Preserved));
    assert_eq!(c.observe(0, occ(1, 10000)), Ok(p::Decision::Activated));
}

#[test]
fn all_refusals_are_atomic_and_stale_jobs_cannot_reactivate() {
    let mut c = controller();
    let before = c.clone();
    let mut wrong = summary(&c, "S");
    wrong.binding.prefix = "other|tail".into();
    assert_eq!(c.stage(11, wrong), Err(p::Error::WrongBinding));
    assert_eq!(c, before);
    let mut wrong = summary(&c, "S");
    wrong.binding.cut_bytes = 6;
    assert_eq!(c.stage(11, wrong), Err(p::Error::WrongBinding));
    assert_eq!(c, before);
    for text in [
        " ".into(),
        "x".repeat(p::MAX_SUMMARY_CHARS + 1),
        "界".repeat(6000),
    ] {
        assert!(c.stage(11, summary(&c, &text)).is_err());
        assert_eq!(c, before);
    }
    let job = summary(&c, "older"); // byte-identical activation must still advance generation
    c.stage(11, job.clone()).unwrap();
    let before = c.clone();
    assert_eq!(c.stage(11, job.clone()), Err(p::Error::AlreadyStaged));
    assert_eq!(c.observe(10, occ(0, 1)), Err(p::Error::ClockRegressed));
    assert_eq!(c.set_expiry(10, 500), Err(p::Error::ClockRegressed));
    assert_eq!(c.stage(10, job.clone()), Err(p::Error::ClockRegressed));
    assert_eq!(
        c.observe(12, occ(0, 0)),
        Err(p::Error::Invalid("occupancy"))
    );
    assert_eq!(
        c.observe(12, occ(2, 1)),
        Err(p::Error::Invalid("occupancy"))
    );
    assert_eq!(c, before);
    c.observe(100, occ(0, 1)).unwrap();
    let before = c.clone();
    assert_eq!(c.prefix(), "older|tail");
    assert_eq!(c.stage(100, job), Err(p::Error::WrongBinding));
    assert_eq!(c, before);
}

#[test]
fn utf8_cuts_and_prefix_bounds() {
    for cut in [0, 1, 4, usize::MAX] {
        assert!(p::Controller::new("é!", cut, 0, 1, 9000).is_err());
        let b = p::Binding {
            generation: 0,
            prefix: "é!".into(),
            cut_bytes: cut,
        };
        assert!(b.input().is_err());
    }
    for ceiling in [0, 10001, u16::MAX] {
        assert!(p::Controller::new("x", 1, 0, 1, ceiling).is_err());
    }
    let mut c = p::Controller::new("é!", 2, 0, 0, 9000).unwrap();
    c.stage(0, summary(&c, "界")).unwrap();
    c.observe(0, occ(0, 1)).unwrap();
    assert_eq!(c.prefix(), "界!");
    let prefix = "x".repeat(p::MAX_PREFIX_BYTES);
    assert!(p::Controller::new(format!("{prefix}x"), 1, 0, 1, 1).is_err());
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
}

#[test]
fn malformed_snapshots_and_generation_overflow_refuse() {
    let c = controller();
    let base = c.snapshot();
    let mut mutations = Vec::new();
    let mut s = base.clone();
    s.version = 2;
    mutations.push(s);
    let mut s = base.clone();
    s.cut_bytes = usize::MAX;
    mutations.push(s);
    let mut s = base.clone();
    s.source_cut_bytes = 0;
    mutations.push(s);
    let mut s = base.clone();
    s.source_prefix = "x".into();
    mutations.push(s);
    let mut s = base.clone();
    s.prefix = "other|tail".into();
    mutations.push(s);
    let mut s = base.clone();
    s.hard_ceiling_bps = 0;
    mutations.push(s);
    let mut s = base.clone();
    s.staged = Some(summary(&c, " "));
    mutations.push(s);
    let mut s = base.clone();
    s.staged = Some(summary(&c, "S"));
    s.staged.as_mut().unwrap().binding.generation = 1;
    mutations.push(s);
    let mut s = base.clone();
    s.generation = 1;
    s.prefix = "     |tail".into();
    mutations.push(s);
    for s in mutations {
        assert!(p::Controller::restore(s).is_err());
    }
    let mut s = base;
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
    let mut json = serde_json::to_value(c.snapshot()).unwrap();
    json["extra"] = true.into();
    assert!(serde_json::from_value::<p::Snapshot>(json).is_err());
}
