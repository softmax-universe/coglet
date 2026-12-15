use coglet_guest_rust::run_compaction::*;

fn binding() -> Binding {
    Binding {
        history_id: "transcript".into(),
        revision: 7,
    }
}
fn run(id: &str, start: u64, end: u64, cost: u64) -> Run {
    Run {
        id: id.into(),
        range: start..end,
        cost,
    }
}
fn history(runs: &[Run]) -> History<'_> {
    History {
        binding: binding(),
        range: 10..20,
        runs,
        active: ActiveTail {
            id: "active".into(),
            range: 18..20,
            cost: 2,
        },
    }
}
fn limits() -> Limits {
    Limits {
        runs_kept: 2,
        retained_cost: 8,
        frozen_cost: 10,
    }
}
fn runs() -> Vec<Run> {
    vec![
        run("a", 10, 12, 4),
        run("b", 12, 16, 4),
        run("c", 16, 18, 2),
    ]
}

#[test]
fn never_split_run() {
    let runs = runs();
    let h = history(&runs);
    let p = plan(&h, &binding(), limits()).unwrap();
    assert_eq!(p.frozen, 10..12);
    assert_eq!((p.frozen_runs, p.frozen_cost, p.retained_cost), (1, 4, 8));
    // Tight budget excludes the *entire* middle run, never its partial records.
    let p = plan(
        &h,
        &binding(),
        Limits {
            retained_cost: 7,
            ..limits()
        },
    )
    .unwrap();
    assert_eq!(p.frozen, 10..16);
    assert_eq!((p.frozen_cost, p.retained_cost), (8, 4));
}

#[test]
fn active_tail_retained() {
    let runs = runs();
    let h = history(&runs);
    let original = h.clone();
    let p = plan(
        &h,
        &binding(),
        Limits {
            runs_kept: 1,
            ..limits()
        },
    )
    .unwrap();
    assert_eq!(p.frozen.end, 16);
    assert!(p.frozen.end < h.active.range.start);
    assert_eq!(h, original);
    assert_eq!(p.retained_cost, 4); // active + newest complete
    let only_active = History {
        runs: &[],
        range: 18..20,
        ..h.clone()
    };
    assert_eq!(
        plan(&only_active, &binding(), limits()).unwrap().frozen,
        18..18
    );
    assert_eq!(
        plan(
            &only_active,
            &binding(),
            Limits {
                retained_cost: 1,
                ..limits()
            }
        ),
        Err(Refusal::CannotFit)
    );
}

#[test]
fn no_legal_range_refuses() {
    let runs = runs();
    let h = history(&runs);
    let before = h.clone();
    for l in [
        Limits {
            retained_cost: 3,
            ..limits()
        }, // newest + active cannot fit
        Limits {
            frozen_cost: 3,
            ..limits()
        }, // smallest prefix too large
        Limits {
            runs_kept: 1,
            frozen_cost: 7,
            ..limits()
        },
    ] {
        assert_eq!(plan(&h, &binding(), l), Err(Refusal::CannotFit));
        assert_eq!(h, before);
    }
    // No skipping an expensive middle run to retain a cheap older run.
    let expensive = vec![
        run("a", 10, 12, 1),
        run("b", 12, 16, 9),
        run("c", 16, 18, 1),
    ];
    assert_eq!(
        plan(
            &history(&expensive),
            &binding(),
            Limits {
                runs_kept: 3,
                retained_cost: 4,
                frozen_cost: 9
            }
        ),
        Err(Refusal::CannotFit)
    );
}

#[test]
fn gaps_refused() {
    for index in 0..3 {
        let mut runs = runs();
        runs[index].range.start += 1;
        assert_eq!(
            plan(&history(&runs), &binding(), limits()),
            Err(Refusal::Gap)
        );
    }
    let mut runs = runs();
    runs[1].range.start -= 1; // overlap is also non-contiguous
    assert_eq!(
        plan(&history(&runs), &binding(), limits()),
        Err(Refusal::Gap)
    );
    let runs = self::runs();
    let mut h = history(&runs);
    h.active.range.start += 1;
    assert_eq!(plan(&h, &binding(), limits()), Err(Refusal::Gap));
    h.active.range.start -= 1;
    h.range.end += 1;
    assert_eq!(plan(&h, &binding(), limits()), Err(Refusal::Gap));
}

#[test]
fn exact_bound() {
    let runs = runs();
    let h = history(&runs);
    let l = Limits {
        frozen_cost: 4,
        ..limits()
    };
    assert!(plan(&h, &binding(), l).is_ok());
    assert_eq!(
        plan(
            &h,
            &binding(),
            Limits {
                frozen_cost: 3,
                ..l
            }
        ),
        Err(Refusal::CannotFit)
    );
    let p = plan(
        &h,
        &binding(),
        Limits {
            retained_cost: 7,
            frozen_cost: 8,
            ..l
        },
    )
    .unwrap();
    assert_eq!(p.frozen_cost, 8);
    assert_eq!(p.retained_cost, 4);
    // Full-width positions and exact u64 accounting are not float-rounded.
    let high = [run("max", u64::MAX - 2, u64::MAX - 1, u64::MAX)];
    let h = History {
        binding: binding(),
        range: u64::MAX - 2..u64::MAX,
        runs: &high,
        active: ActiveTail {
            id: "tail".into(),
            range: u64::MAX - 1..u64::MAX,
            cost: 0,
        },
    };
    let l = Limits {
        retained_cost: u64::MAX,
        frozen_cost: 0,
        runs_kept: 1,
    };
    assert_eq!(plan(&h, &binding(), l).unwrap().retained_cost, u64::MAX);
    assert_eq!(
        plan(
            &h,
            &binding(),
            Limits {
                retained_cost: u64::MAX - 1,
                ..l
            }
        ),
        Err(Refusal::CannotFit)
    );
}

#[test]
fn replay_identical() {
    let runs = runs();
    let h = history(&runs);
    let p = plan(&h, &binding(), limits());
    for _ in 0..100 {
        assert_eq!(plan(&h.clone(), &binding(), limits()), p);
    }
    let mut expected = binding();
    expected.revision += 1;
    assert_eq!(plan(&h, &expected, limits()), Err(Refusal::BindingMismatch));
    expected = binding();
    expected.history_id = "other".into();
    assert_eq!(plan(&h, &expected, limits()), Err(Refusal::BindingMismatch));
}

#[test]
fn invalid_metadata_refuses_whole_operation() {
    let mut runs = runs();
    runs[0].id = "\u{0085}".into(); // invalid even in discarded history
    assert_eq!(
        plan(&history(&runs), &binding(), limits()),
        Err(Refusal::InvalidId)
    );
    runs[0].id = "c".into();
    assert_eq!(
        plan(&history(&runs), &binding(), limits()),
        Err(Refusal::DuplicateRun)
    );
    runs[0].id = "active".into();
    assert_eq!(
        plan(&history(&runs), &binding(), limits()),
        Err(Refusal::DuplicateRun)
    );
    runs[0].id = "x".repeat(MAX_ID_BYTES + 1);
    assert_eq!(
        plan(&history(&runs), &binding(), limits()),
        Err(Refusal::InvalidId)
    );
    runs[0].id = "é".repeat(MAX_ID_BYTES / 2);
    assert!(plan(&history(&runs), &binding(), limits()).is_ok());
    runs[0].range = 10..10;
    assert_eq!(
        plan(&history(&runs), &binding(), limits()),
        Err(Refusal::InvalidRange)
    );
    let mut h = history(&[]);
    h.range = 20..20;
    h.active.range = 20..20;
    h.active.cost = 0;
    assert_eq!(plan(&h, &binding(), limits()).unwrap().frozen, 20..20);
    h.active.cost = 1;
    assert_eq!(plan(&h, &binding(), limits()), Err(Refusal::InvalidRange));
    assert_eq!(
        plan(
            &h,
            &binding(),
            Limits {
                runs_kept: 0,
                ..limits()
            }
        ),
        Err(Refusal::InvalidLimits)
    );
    assert_eq!(
        plan(
            &h,
            &binding(),
            Limits {
                runs_kept: MAX_RUNS + 1,
                ..limits()
            }
        ),
        Err(Refusal::InvalidLimits)
    );
}

#[test]
fn limits_and_overflow() {
    let runs: Vec<_> = (0..MAX_RUNS)
        .map(|i| run(&i.to_string(), i as u64, i as u64 + 1, 0))
        .collect();
    let h = History {
        binding: binding(),
        range: 0..MAX_RUNS as u64,
        runs: &runs,
        active: ActiveTail {
            id: "tail".into(),
            range: MAX_RUNS as u64..MAX_RUNS as u64,
            cost: 0,
        },
    };
    let l = Limits {
        runs_kept: MAX_RUNS,
        retained_cost: 0,
        frozen_cost: 0,
    };
    assert_eq!(plan(&h, &binding(), l).unwrap().frozen_runs, 0);
    let mut extra = runs.clone();
    extra.push(run("extra", MAX_RUNS as u64, MAX_RUNS as u64 + 1, 0));
    assert_eq!(
        plan(&History { runs: &extra, ..h }, &binding(), l),
        Err(Refusal::RunLimit)
    );
    let mut runs = self::runs();
    runs[0].cost = u64::MAX;
    assert_eq!(
        plan(&history(&runs), &binding(), limits()),
        Err(Refusal::Overflow)
    );
    runs[0].cost = u64::MAX - 6;
    // Complete total fits; adding active tail overflows.
    assert_eq!(
        plan(&history(&runs), &binding(), limits()),
        Err(Refusal::Overflow)
    );
}

#[test]
fn exhaustive_small_cut_oracle() {
    for a in 0..4 {
        for b in 0..4 {
            for c in 0..4 {
                for tail in 0..3 {
                    let runs = vec![
                        run("a", 10, 12, a),
                        run("b", 12, 16, b),
                        run("c", 16, 18, c),
                    ];
                    let mut h = history(&runs);
                    h.active.cost = tail;
                    for kept in 1..=3 {
                        for budget in 0..12 {
                            for frozen in 0..12 {
                                let l = Limits {
                                    runs_kept: kept,
                                    retained_cost: budget,
                                    frozen_cost: frozen,
                                };
                                // Enumerate every legal boundary; first legal cut is
                                // smallest prefix (greatest retained suffix).
                                let cut = (0..3).find(|&cut| {
                                    3 - cut <= kept
                                        && runs[cut..].iter().map(|r| r.cost).sum::<u64>() + tail
                                            <= budget
                                        && runs[..cut].iter().map(|r| r.cost).sum::<u64>() <= frozen
                                });
                                match (cut, plan(&h, &binding(), l)) {
                                    (Some(cut), Ok(p)) => assert_eq!(p.frozen_runs, cut),
                                    (None, Err(Refusal::CannotFit)) => {}
                                    other => panic!(
                                        "oracle mismatch: {other:?}, {l:?}, {runs:?}, {tail}"
                                    ),
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
