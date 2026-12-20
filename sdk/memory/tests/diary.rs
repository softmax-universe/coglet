use coglet_memory::diary::*;

fn run(id: &str, coglet: &str, at_ms: u64, facts: &[&str]) -> RunCompletion {
    RunCompletion {
        run_id: id.into(),
        coglet: coglet.into(),
        outcome: Outcome::Completed,
        at_ms,
        facts: facts.iter().map(|f| f.to_string()).collect(),
    }
}

fn batch(run_id: &str, seq: u64, cost: u32) -> Batch {
    Batch {
        run_id: run_id.into(),
        seq,
        cost,
        text: format!("{run_id}/{seq}"),
    }
}

/// Runs r0..r{n}: run i has i%3+1 batches.
fn transcript(n: usize) -> Vec<Batch> {
    let mut out = Vec::new();
    for i in 0..n {
        for seq in 0..(i % 3 + 1) {
            out.push(batch(&format!("r{i}"), seq as u64, 10));
        }
    }
    out
}

fn diary_of(n: usize) -> Diary {
    let mut diary = Diary::new();
    for i in 0..n {
        let coglet = if i % 2 == 0 { "speaker" } else { "builder" };
        diary
            .record_run(&run(
                &format!("r{i}"),
                coglet,
                i as u64 * 10,
                &["did a thing"],
            ))
            .unwrap();
    }
    diary
}

#[test]
fn diary_entries_are_deterministic_on_run_completion() {
    let completion = run("r1", "builder", 5, &["opened PR 12", "waited on CI"]);
    assert_eq!(
        narrate(&completion).unwrap(),
        "I finished run r1 in builder: opened PR 12; waited on CI."
    );
    let mut failed = completion.clone();
    failed.outcome = Outcome::Failed;
    failed.facts.clear();
    assert_eq!(
        narrate(&failed).unwrap(),
        "I failed in run r1 in builder: nothing notable."
    );

    let (mut a, mut b) = (Diary::new(), Diary::new());
    for diary in [&mut a, &mut b] {
        diary.record_run(&completion).unwrap();
        diary
            .record_run(&run("r2", "speaker", 9, &["greeted the user"]))
            .unwrap();
    }
    assert_eq!(a, b);
    assert_eq!(a.encode(), b.encode());
    let first = a.entries()[0].clone();
    assert_eq!(
        (first.index, first.text.as_str()),
        (
            0,
            "I finished run r1 in builder: opened PR 12; waited on CI."
        )
    );
    assert_ne!(a.entries()[1].digest, first.digest);

    // Append-only: earlier entries and digests never change.
    a.record_run(&run("r3", "builder", 10, &[])).unwrap();
    assert_eq!(a.entries()[0], first);
    assert_eq!(Diary::parse(&a.encode()).unwrap(), a);
}

#[test]
fn diary_refuses_bad_runs_and_tampered_storage() {
    let mut diary = Diary::new();
    diary.record_run(&run("r1", "a", 5, &["x"])).unwrap();
    assert_eq!(
        diary.record_run(&run("r1", "a", 6, &["x"])),
        Err(Error::DuplicateRun)
    );
    assert_eq!(
        diary.record_run(&run("r2", "a", 4, &["x"])),
        Err(Error::Invalid("time order"))
    );
    assert_eq!(
        diary.record_run(&run("", "a", 6, &["x"])),
        Err(Error::Invalid("run_id"))
    );
    assert_eq!(
        diary.record_run(&run("r2", "a", 6, &["bad\nfact"])),
        Err(Error::Invalid("fact"))
    );
    let long = "x".repeat(MAX_FACT_BYTES + 1);
    assert_eq!(
        diary.record_run(&run("r2", "a", 6, &[&long])),
        Err(Error::Limit("fact bytes"))
    );
    let many = vec!["x"; MAX_FACTS + 1];
    assert_eq!(
        diary.record_run(&run("r2", "a", 6, &many)),
        Err(Error::Limit("facts"))
    );
    assert_eq!(diary.len(), 1, "rejected runs leave no entry");

    let bytes = String::from_utf8(diary_of(3).encode()).unwrap();
    let tampered = bytes.replace("did a thing", "did another thing");
    assert_eq!(
        Diary::parse(tampered.as_bytes()),
        Err(Error::Mismatch("diary chain"))
    );
    assert_eq!(
        Diary::parse(bytes.trim_end().as_bytes()),
        Err(Error::NotCanonical)
    );
    let reordered: Vec<&str> = bytes.lines().rev().collect();
    assert!(Diary::parse((reordered.join("\n") + "\n").as_bytes()).is_err());
}

#[test]
fn compaction_never_splits_a_turn_or_batch() {
    for n in 1..=12 {
        let batches = transcript(n);
        for runs_kept in 1..=7 {
            for budget in [0u64, 10, 25, 55, 100, u64::MAX] {
                let cut = select_cut(&batches, runs_kept, budget).unwrap();
                assert!(
                    cut == 0
                        || cut == batches.len()
                        || batches[cut - 1].run_id != batches[cut].run_id,
                    "cut {cut} splits a run (n={n} kept={runs_kept} budget={budget})"
                );
                assert!(cut < batches.len(), "newest run must stay raw");
                let kept: Vec<&str> = {
                    let mut ids: Vec<&str> =
                        batches[cut..].iter().map(|b| b.run_id.as_str()).collect();
                    ids.dedup();
                    ids
                };
                assert!(kept.len() <= runs_kept);
                if kept.len() > 1 {
                    let cost: u64 = batches[cut..].iter().map(|b| u64::from(b.cost)).sum();
                    assert!(cost <= budget);
                }
            }
        }
    }
    // Default policy keeps RUNS_KEPT whole runs.
    let batches = transcript(8);
    let cut = select_cut(&batches, RUNS_KEPT, u64::MAX).unwrap();
    assert_eq!(batches[cut].run_id, "r3");
    // Newest run alone exceeds the budget: still kept whole, never half summarized.
    let cut = select_cut(&batches, RUNS_KEPT, 1).unwrap();
    assert_eq!(batches[cut].run_id, "r7");
    assert_eq!(select_cut(&transcript(1), 5, 0).unwrap(), 0);
    assert_eq!(select_cut(&[], 5, 0).unwrap(), 0);
    assert_eq!(select_cut(&batches, 0, 0), Err(Error::Invalid("runs_kept")));

    let mut interleaved = transcript(3);
    interleaved.push(batch("r0", 9, 1));
    assert_eq!(select_cut(&interleaved, 2, 100), Err(Error::Interleaved));
}

#[test]
fn compaction_includes_recent_diary_with_transcript_precedence() {
    let batches = transcript(8);
    let diary = diary_of(8);
    assert!(
        plan_compaction(
            &batches,
            "speaker",
            &diary,
            Policy {
                runs_kept: 8,
                ..Policy::default()
            }
        )
        .unwrap()
        .is_none()
    );

    let plan = plan_compaction(&batches, "speaker", &diary, Policy::default())
        .unwrap()
        .unwrap();
    assert_eq!(plan.summarized_runs, ["r0", "r1", "r2"]);
    assert_eq!(batches[plan.cut].run_id, "r3");
    assert!(plan.prompt.starts_with(TRANSCRIPT_WINS_RULE));
    for entry in diary.entries() {
        assert!(
            plan.prompt.contains(&entry.text),
            "diary entry {} missing",
            entry.index
        );
    }
    // Own summarized runs are marked transcript-governed; siblings' and kept runs are not.
    let line = |i: u64| {
        plan.prompt
            .lines()
            .find(|l| l.starts_with(&format!("- [#{i} ")))
            .unwrap()
    };
    assert!(line(0).ends_with("[transcript governs]"), "{}", line(0));
    assert!(line(2).ends_with("[transcript governs]"));
    assert!(
        !line(1).contains("governs"),
        "builder is not this transcript"
    );
    assert!(!line(4).contains("governs"), "r4 is still raw");
    // Summarized transcript is in the prompt; the raw tail is not.
    assert!(plan.prompt.contains("[run r2 batch 0] r2/0"));
    assert!(!plan.prompt.contains("r3/0"));
    assert_eq!(plan.diary.count, 8);

    // Bounded to the newest diary_lines, oldest first.
    let small = plan_compaction(
        &batches,
        "speaker",
        &diary,
        Policy {
            diary_lines: 2,
            ..Policy::default()
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!((small.diary.first, small.diary.count), (6, 2));
    assert!(!small.prompt.contains("- [#5 "));
    assert!(small.prompt.contains("- [#7 "));

    // Pure function of inputs.
    assert_eq!(
        plan,
        plan_compaction(&batches, "speaker", &diary, Policy::default())
            .unwrap()
            .unwrap()
    );
    let big = diary_of(200);
    assert_eq!(big.recent(500).len(), RECENT_ENTRIES);
}

#[test]
fn replay_records_diary_injection_as_explicit_input_boundary() {
    let mut diary = diary_of(4);
    let mut trace = Trace::new();
    trace
        .push(Record::Event {
            step: 0,
            id: "wake".into(),
        })
        .unwrap();
    let injected = trace.inject_diary(1, &diary, 3).unwrap();
    trace
        .push(Record::Event {
            step: 2,
            id: "user.msg".into(),
        })
        .unwrap();
    let plan = plan_compaction(&transcript(8), "speaker", &diary, Policy::default())
        .unwrap()
        .unwrap();
    trace.record_compaction(3, &plan).unwrap();

    // The boundary names the exact range and digests, in the frozen bytes.
    let frozen = trace.freeze();
    let text = String::from_utf8(frozen.clone()).unwrap();
    assert!(text.contains(r#""kind":"diary_injection""#), "{text}");
    assert!(text.contains(r#""kind":"compaction""#));
    match &trace.records()[1] {
        Record::DiaryInjection { step: 1, diary: d } => {
            assert_eq!((d.first, d.count), (1, 3));
            assert_eq!(d.head_digest, diary.entries()[3].digest);
        }
        other => panic!("expected explicit diary boundary, got {other:?}"),
    }
    assert_eq!(Trace::thaw(&frozen).unwrap(), trace);

    // The diary keeps growing after the trace froze; replay still reproduces the same text.
    diary
        .record_run(&run("r4", "builder", 99, &["later work"]))
        .unwrap();
    let replayed = Trace::thaw(&frozen).unwrap().replay(&diary).unwrap();
    assert_eq!(replayed.len(), 2, "events are not diary boundaries");
    assert_eq!(
        (replayed[0].step, replayed[0].text.as_str()),
        (1, injected.as_str())
    );
    assert_eq!(replayed[1].step, 3);
    assert!(!replayed[0].text.contains("later work"));
    assert_eq!(
        replayed,
        Trace::thaw(&frozen).unwrap().replay(&diary).unwrap()
    );

    // A diary that diverges from the recorded range is refused, not silently re-rendered.
    let mut other = Diary::new();
    for i in 0..4 {
        other
            .record_run(&run(
                &format!("r{i}"),
                "speaker",
                i as u64 * 10,
                &["different"],
            ))
            .unwrap();
    }
    assert!(matches!(
        Trace::thaw(&frozen).unwrap().replay(&other),
        Err(Error::Mismatch(_))
    ));
    assert_eq!(
        Trace::thaw(&frozen).unwrap().replay(&Diary::new()),
        Err(Error::Mismatch("diary range"))
    );
}

#[test]
fn trace_steps_must_strictly_increase() {
    let mut trace = Trace::new();
    trace
        .push(Record::Event {
            step: 1,
            id: "a".into(),
        })
        .unwrap();
    assert_eq!(
        trace.push(Record::Event {
            step: 1,
            id: "b".into()
        }),
        Err(Error::Invalid("step order"))
    );
    assert_eq!(
        trace.inject_diary(0, &Diary::new(), 5),
        Err(Error::Invalid("step order"))
    );
    assert_eq!(
        Trace::thaw(b"{\"kind\":\"event\",\"step\":0,\"id\":\"a\"}"),
        Err(Error::NotCanonical)
    );
    // An empty diary injection is still an explicit boundary.
    trace.inject_diary(2, &Diary::new(), 5).unwrap();
    assert_eq!(trace.replay(&Diary::new()).unwrap()[0].text, "");
}
