//! Ports the repository fast-loop attention behavior vectors to the public SDK.
//! No guest host, provider, real memory write, scheduling or wall clock.
use coglet_surface_rust::attention_context::*;

fn f(text: &str) -> Fragment {
    Fragment {
        text: text.into(),
        tokens: text.len() as u64,
    }
}
fn state() -> Attention {
    Attention::new(Limits::default(), f("SYSTEM\n"), f("PRESENCE\n")).unwrap()
}
fn event(a: &mut Attention, now: u64, text: &str, completed: bool) -> u64 {
    let Output::Event { seq } = a
        .apply(
            now,
            Input::Event {
                fragment: f(text),
                completed,
            },
        )
        .unwrap()
    else {
        panic!()
    };
    seq
}
fn begin(a: &mut Attention, now: u64) -> Snapshot {
    let Output::Summarize(s) = a.apply(now, Input::Begin).unwrap() else {
        panic!()
    };
    s
}
fn note(a: &mut Attention, now: u64, generation: u64) -> Output {
    a.apply(
        now,
        Input::Note {
            generation,
            fragment: f(&format!("NOTE {generation}\n")),
        },
    )
    .unwrap()
}
fn refuses(a: &mut Attention, now: u64, input: Input, error: Error) {
    let before = a.clone();
    assert_eq!(a.apply(now, input), Err(error));
    assert_eq!(*a, before, "refusal changed state");
}
fn ack(old: u64, new: u64, persisted: bool) -> Input {
    Input::Acknowledge {
        evicted_generation: old,
        replacement_generation: new,
        persisted,
    }
}

#[test]
fn late_note_preserves_new_events() {
    let mut a = state();
    event(&mut a, 1, "old\n", true);
    let s = begin(&mut a, 2);
    assert_eq!(
        (s.first, s.through, s.prompt),
        (
            1,
            1,
            Prompt {
                text: "old\n".into(),
                tokens: 4
            }
        )
    );
    let later = event(&mut a, 3, "later\n", true);
    refuses(
        &mut a,
        4,
        Input::Note {
            generation: 0,
            fragment: f("stale"),
        },
        Error::StaleGeneration,
    );
    assert_eq!(
        note(&mut a, 4, s.generation),
        Output::Noted { generation: 1 }
    );
    assert_eq!(a.recent_sequences(), vec![later]);
    assert_eq!(
        a.prompt(),
        Prompt {
            text: "SYSTEM\nPRESENCE\nNOTE 1\nlater\n".into(),
            tokens: 29
        }
    );
    refuses(
        &mut a,
        100_000_000,
        Input::Note {
            generation: 1,
            fragment: f("duplicate"),
        },
        Error::StaleGeneration,
    );
    // A completed prefix must stop at the first incomplete event.
    event(&mut a, 5, "partial\n", false);
    event(&mut a, 6, "after partial\n", true);
    let s = begin(&mut a, 7);
    assert_eq!((s.first, s.through), (later, later));
    note(&mut a, 8, s.generation);
    refuses(&mut a, 9, Input::Begin, Error::NoCompletedPrefix);
    a.apply(9, Input::Complete { seq: 3 }).unwrap();
    assert_eq!(begin(&mut a, 9).prompt.text, "partial\nafter partial\n");
}

#[test]
fn rollover_requires_acknowledgment() {
    let mut a = state();
    for n in 1..=4 {
        event(&mut a, n, "event\n", true);
        let s = begin(&mut a, n);
        let out = note(&mut a, n, s.generation);
        assert_eq!(
            out,
            if n == 4 {
                Output::AwaitingPersistence { generation: 4 }
            } else {
                Output::Noted { generation: n }
            }
        );
    }
    assert_eq!(
        a.notes().iter().map(|n| n.generation).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert_eq!(a.eviction().unwrap().fragment.text, "NOTE 1\n");
    assert_eq!(a.pending().unwrap().generation, 4);
    refuses(&mut a, 5, ack(1, 4, false), Error::PersistenceNotSuccessful);
    for input in [ack(0, 4, true), ack(1, 3, true), ack(2, 4, true)] {
        refuses(&mut a, 5, input, Error::StaleAcknowledgment);
    }
    for n in 5..=500 {
        event(&mut a, n, "raw\n", true);
        refuses(&mut a, n, Input::Begin, Error::Busy);
        assert_eq!(a.eviction().unwrap().generation, 1);
        assert_eq!(a.pending().unwrap().generation, 4);
        assert!(a.prompt().text.len() <= 16 + 3 * 64 + 512);
    }
    a.apply(501, ack(1, 4, true)).unwrap();
    assert_eq!(
        a.notes().iter().map(|n| n.generation).collect::<Vec<_>>(),
        vec![2, 3, 4]
    );
    assert!(a.pending().is_none());
    assert_eq!(a.recent_sequences(), (477..=500).collect::<Vec<_>>());
    refuses(&mut a, 502, ack(1, 4, true), Error::StaleAcknowledgment);
    let s = begin(&mut a, 502);
    note(&mut a, 503, s.generation);
    refuses(&mut a, 504, ack(1, 4, true), Error::StaleAcknowledgment);
    assert_eq!(a.eviction().unwrap().generation, 2);
    a.apply(504, ack(2, 5, true)).unwrap();
}

#[test]
fn limits_refuse_atomically() {
    let mut a = state();
    assert_eq!(
        a.apply(
            1,
            Input::Event {
                fragment: Fragment {
                    text: "é".repeat(256),
                    tokens: 512
                },
                completed: true
            }
        ),
        Ok(Output::Event { seq: 1 })
    );
    for fragment in [
        Fragment {
            text: "é".repeat(257),
            tokens: 1,
        },
        Fragment {
            text: "x".into(),
            tokens: 513,
        },
    ] {
        refuses(
            &mut a,
            24_000_002,
            Input::Event {
                fragment,
                completed: true,
            },
            Error::LimitExceeded,
        );
    }
    for fragment in [
        f(""),
        Fragment {
            text: "x".into(),
            tokens: 0,
        },
        Fragment {
            text: "x".repeat(8193),
            tokens: 1,
        },
        Fragment {
            text: "x".into(),
            tokens: u64::MAX,
        },
    ] {
        refuses(
            &mut a,
            24_000_002,
            Input::Presence(fragment),
            Error::InvalidFragment,
        );
    }
    a.apply(24_000_001, Input::Prompt).unwrap();
    assert_eq!(a.recent_sequences(), vec![1]); // exact inclusive TTL
    a.apply(24_000_002, Input::Prompt).unwrap();
    assert!(a.recent_sequences().is_empty());
    refuses(&mut a, 1, Input::Prompt, Error::TimeReversed);
    refuses(
        &mut a,
        24_000_003,
        Input::Complete { seq: 1 },
        Error::UnknownEvent,
    );
    event(&mut a, 24_000_003, "raw", true);
    let s = begin(&mut a, 24_000_003);
    for fragment in [
        Fragment {
            text: "é".repeat(33),
            tokens: 1,
        },
        Fragment {
            text: "x".into(),
            tokens: 65,
        },
    ] {
        refuses(
            &mut a,
            100_000_000,
            Input::Note {
                generation: s.generation,
                fragment,
            },
            Error::LimitExceeded,
        );
    }
    a.apply(
        24_000_003,
        Input::Note {
            generation: s.generation,
            fragment: Fragment {
                text: "é".repeat(32),
                tokens: 64,
            },
        },
    )
    .unwrap();
    assert_eq!(a.notes()[0].fragment.text.len(), 64);
    // Count and aggregate byte/token sawtooth boundaries independently.
    for limits in [
        Limits {
            recent_max: 2,
            ..Limits::default()
        },
        Limits {
            recent_bytes: 2,
            ..Limits::default()
        },
        Limits {
            recent_tokens: 2,
            ..Limits::default()
        },
    ] {
        let mut a = Attention::new(limits, f("s"), f("p")).unwrap();
        for n in 1..=3 {
            event(&mut a, n, "x", true);
        }
        assert_eq!(a.recent_sequences(), vec![2, 3]);
    }
    let valid = Limits {
        recent_us: 3_600_000_000,
        recent_bytes: 32768,
        recent_tokens: 32768,
        recent_max: 256,
        notes_max: 32,
        note_bytes: 2048,
        note_tokens: 2048,
    };
    assert!(Attention::new(valid.clone(), f("s"), f("p")).is_ok());
    let invalid = [
        Limits {
            recent_us: 0,
            ..valid.clone()
        },
        Limits {
            recent_us: 3_600_000_001,
            ..valid.clone()
        },
        Limits {
            recent_bytes: 32769,
            ..valid.clone()
        },
        Limits {
            recent_tokens: 32769,
            ..valid.clone()
        },
        Limits {
            recent_max: 257,
            ..valid.clone()
        },
        Limits {
            notes_max: 33,
            ..valid.clone()
        },
        Limits {
            note_bytes: 2049,
            ..valid.clone()
        },
        Limits {
            note_tokens: 2049,
            ..valid.clone()
        },
        Limits {
            recent_bytes: 0,
            ..valid.clone()
        },
        Limits {
            recent_tokens: 0,
            ..valid.clone()
        },
        Limits {
            recent_max: 0,
            ..valid.clone()
        },
        Limits {
            notes_max: 0,
            ..valid.clone()
        },
        Limits {
            note_bytes: 0,
            ..valid.clone()
        },
        Limits {
            note_tokens: 0,
            ..valid
        },
    ];
    for limits in invalid {
        assert_eq!(
            Attention::new(limits, f("s"), f("p")),
            Err(Error::InvalidLimits)
        );
    }
}

#[test]
fn two_hour_replay_bounded_prompts() {
    let mut live = state();
    let mut trace = Vec::new();
    let mut expected = Vec::new();
    fn record(
        a: &mut Attention,
        trace: &mut Vec<(u64, Input)>,
        expected: &mut Vec<(Output, Attention)>,
        now: u64,
        input: Input,
    ) -> Output {
        let out = a.apply(now, input.clone()).unwrap();
        trace.push((now, input));
        expected.push((out.clone(), a.clone()));
        out
    }
    // Same 1 Hz voice, 12 s note cadence, 3 newer-event delayed completion,
    // supplied exact fragments and note text as fast-loop's existing vectors.
    for second in 0..7200u64 {
        let now = second * 1_000_000;
        record(
            &mut live,
            &mut trace,
            &mut expected,
            now,
            Input::Event {
                fragment: f("voice event\n"),
                completed: true,
            },
        );
        if second % 12 == 0 {
            let Output::Summarize(s) =
                record(&mut live, &mut trace, &mut expected, now, Input::Begin)
            else {
                panic!()
            };
            for d in 1..=3 {
                record(
                    &mut live,
                    &mut trace,
                    &mut expected,
                    now + d,
                    Input::Event {
                        fragment: f("during note\n"),
                        completed: true,
                    },
                );
            }
            record(
                &mut live,
                &mut trace,
                &mut expected,
                now + 4,
                Input::Note {
                    generation: s.generation,
                    fragment: f("I kept the goal.\n"),
                },
            );
            if let Some(old) = live.eviction() {
                let old = old.generation;
                record(
                    &mut live,
                    &mut trace,
                    &mut expected,
                    now + 5,
                    ack(old, s.generation, true),
                );
            }
        }
        let Output::Prompt(prompt) =
            record(&mut live, &mut trace, &mut expected, now + 6, Input::Prompt)
        else {
            panic!()
        };
        assert!(prompt.text.starts_with("SYSTEM\nPRESENCE\n"));
        assert!(prompt.text.len() <= 16 + 3 * 64 + 512);
        assert!(prompt.tokens <= 16 + 3 * 64 + 512);
        assert!(live.recent_sequences().len() <= 24);
        assert!(live.notes().len() <= 3);
    }
    let mut replay = state();
    for ((now, input), (output, state)) in trace.into_iter().zip(expected) {
        assert_eq!(replay.apply(now, input).unwrap(), output);
        assert_eq!(
            replay.prompt().text.as_bytes(),
            state.prompt().text.as_bytes()
        );
        assert_eq!(replay, state);
    }
    assert_eq!(replay, live);
}

// Acceptance audit (docs/ideas/two-timescale-attention-context.md):
// - bounded prompt over a scripted 2-hour session: `two_hour_replay_bounded_prompts`
//   (default limits) and `two_hour_session_bounded_at_maximum_limits` (ceilings).
// - note empties the recent window / notes past notes_max reach memory first:
//   `note_empties_recent_window`, `evicted_notes_reach_memory_before_drop`,
//   plus the ack protocol in `rollover_requires_acknowledgment`.
// - replay reproduces each step context exactly: `two_hour_replay_bounded_prompts`
//   (generated trace) and `frozen_trace_replays_exact_contexts` (literal trace).

#[test]
fn two_hour_session_bounded_at_maximum_limits() {
    let limits = Limits {
        recent_us: 3_600_000_000,
        recent_bytes: 32768,
        recent_tokens: 32768,
        recent_max: 256,
        notes_max: 32,
        note_bytes: 2048,
        note_tokens: 2048,
    };
    let big = |c: char, n: usize| f(&c.to_string().repeat(n));
    let (system, presence) = (big('S', 8192), big('P', 8192));
    let mut a = Attention::new(limits, system.clone(), presence.clone()).unwrap();
    let ceiling = 2 * 8192 + 32 * 2048 + 32768;
    let mut texts = std::collections::HashMap::new();
    let mut max_seen = 0;
    // 7200 s at 0.5 Hz of 600-byte events; a 2048-byte note every 60 s.
    for step in 0..3600u64 {
        let now = step * 2_000_000;
        let text = format!("{step:0>600}");
        let seq = event(&mut a, now, &text, true);
        texts.insert(seq, text);
        if step % 30 == 29 {
            let s = begin(&mut a, now + 1);
            let out = a
                .apply(
                    now + 2,
                    Input::Note {
                        generation: s.generation,
                        fragment: big('n', 2048),
                    },
                )
                .unwrap();
            if let Output::AwaitingPersistence { generation } = out {
                let old = a.eviction().unwrap().generation;
                a.apply(now + 3, ack(old, generation, true)).unwrap();
            }
        }
        let prompt = a.prompt();
        // Only system, presence, notes and recent events contribute.
        let expected: usize = system.text.len()
            + presence.text.len()
            + a.notes()
                .iter()
                .map(|n| n.fragment.text.len())
                .sum::<usize>()
            + a.recent_sequences()
                .iter()
                .map(|s| texts[s].len())
                .sum::<usize>();
        assert_eq!(prompt.text.len(), expected);
        assert!(prompt.text.len() <= ceiling && prompt.tokens as usize <= ceiling);
        assert!(a.notes().len() <= 32 && a.recent_sequences().len() <= 256);
        max_seen = max_seen.max(prompt.text.len());
    }
    // The session reached steady state rather than passing vacuously.
    assert_eq!(a.notes().len(), 32);
    assert!(max_seen > 32 * 2048);
}

#[test]
fn note_empties_recent_window() {
    let mut a = state();
    let seqs: Vec<u64> = (1..=5).map(|n| event(&mut a, n, "e\n", true)).collect();
    assert_eq!(a.recent_sequences(), seqs);
    let s = begin(&mut a, 6);
    assert_eq!((s.first, s.through), (1, 5));
    // Nothing arrived while the note was written: the window is empty after it.
    note(&mut a, 7, s.generation);
    assert!(a.recent_sequences().is_empty());
    assert_eq!(a.prompt().text, "SYSTEM\nPRESENCE\nNOTE 1\n");
    // The summarised events were caller-journaled; a later note starts afresh.
    let later = event(&mut a, 8, "next\n", true);
    assert_eq!(a.recent_sequences(), vec![later]);
    let s = begin(&mut a, 9);
    assert_eq!((s.first, s.through), (later, later));
    note(&mut a, 10, s.generation);
    assert!(a.recent_sequences().is_empty());
}

#[test]
fn evicted_notes_reach_memory_before_drop() {
    let mut a = state();
    // Stand-in for `memory.write` tagged `attention.note`; written before ack.
    let mut memory: Vec<(u64, String)> = vec![];
    let mut all_notes = vec![];
    for n in 1..=40u64 {
        event(&mut a, n * 10, "event\n", true);
        let s = begin(&mut a, n * 10 + 1);
        all_notes.push(format!("NOTE {}\n", s.generation));
        match note(&mut a, n * 10 + 2, s.generation) {
            Output::Noted { .. } => assert!(n <= 3, "full tier must await persistence"),
            Output::AwaitingPersistence { generation } => {
                assert!(n > 3);
                let before = a.prompt();
                let old = a.eviction().unwrap().clone();
                // Not persisted yet: the oldest note must still be in the prompt.
                assert!(before.text.contains(&old.fragment.text));
                refuses(
                    &mut a,
                    n * 10 + 3,
                    ack(old.generation, generation, false),
                    Error::PersistenceNotSuccessful,
                );
                assert_eq!(a.prompt(), before);
                memory.push((old.generation, old.fragment.text.clone()));
                a.apply(n * 10 + 4, ack(old.generation, generation, true))
                    .unwrap();
                assert!(!a.prompt().text.contains(&old.fragment.text));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(a.notes().len(), (n as usize).min(3));
    }
    // Every note is either still in context or already in memory, in order, once.
    let mut seen: Vec<String> = memory.iter().map(|(_, t)| t.clone()).collect();
    seen.extend(a.notes().iter().map(|n| n.fragment.text.clone()));
    assert_eq!(seen, all_notes);
    assert_eq!(memory.len(), 37);
    assert!(memory.windows(2).all(|w| w[0].0 < w[1].0));
}

#[test]
fn frozen_trace_replays_exact_contexts() {
    let p = |t: &str| Prompt {
        text: t.into(),
        tokens: t.len() as u64,
    };
    let snap = |generation, first, through, t: &str| {
        Output::Summarize(Snapshot {
            generation,
            first,
            through,
            prompt: p(t),
        })
    };
    let ev = |t: &str, completed| Input::Event {
        fragment: f(t),
        completed,
    };
    let nt = |generation, t: &str| Input::Note {
        generation,
        fragment: f(t),
    };
    let s0 = "SYSTEM\nPRESENCE\n";
    let s2 = "SYSTEM\nPRESENCE2\n";
    let at = |prefix: &str, rest: &str| format!("{prefix}{rest}");
    // (logical_us, input, expected output, exact context afterwards)
    let trace: Vec<(u64, Input, Output, String)> = vec![
        (0, ev("a\n", true), Output::Event { seq: 1 }, at(s0, "a\n")),
        (
            1,
            ev("b\n", false),
            Output::Event { seq: 2 },
            at(s0, "a\nb\n"),
        ),
        (2, Input::Begin, snap(1, 1, 1, "a\n"), at(s0, "a\nb\n")),
        (
            3,
            ev("c\n", true),
            Output::Event { seq: 3 },
            at(s0, "a\nb\nc\n"),
        ),
        (
            4,
            nt(1, "N1\n"),
            Output::Noted { generation: 1 },
            at(s0, "N1\nb\nc\n"),
        ),
        (
            5,
            Input::Presence(f("PRESENCE2\n")),
            Output::PresenceUpdated,
            at(s2, "N1\nb\nc\n"),
        ),
        // b (t=1) is 24_000_001us old and expires; c (t=3) is exactly at the limit.
        (
            24_000_002,
            Input::Prompt,
            Output::Prompt(p(&at(s2, "N1\nc\n"))),
            at(s2, "N1\nc\n"),
        ),
        (
            24_000_003,
            Input::Begin,
            snap(2, 3, 3, "c\n"),
            at(s2, "N1\nc\n"),
        ),
        (
            24_000_003,
            nt(2, "N2\n"),
            Output::Noted { generation: 2 },
            at(s2, "N1\nN2\n"),
        ),
        (
            24_000_006,
            ev("d\n", true),
            Output::Event { seq: 4 },
            at(s2, "N1\nN2\nd\n"),
        ),
        (
            24_000_007,
            Input::Begin,
            snap(3, 4, 4, "d\n"),
            at(s2, "N1\nN2\nd\n"),
        ),
        (
            24_000_008,
            nt(3, "N3\n"),
            Output::Noted { generation: 3 },
            at(s2, "N1\nN2\nN3\n"),
        ),
        (
            24_000_009,
            ev("e\n", true),
            Output::Event { seq: 5 },
            at(s2, "N1\nN2\nN3\ne\n"),
        ),
        (
            24_000_010,
            Input::Begin,
            snap(4, 5, 5, "e\n"),
            at(s2, "N1\nN2\nN3\ne\n"),
        ),
        (
            24_000_011,
            ev("f\n", true),
            Output::Event { seq: 6 },
            at(s2, "N1\nN2\nN3\ne\nf\n"),
        ),
        // Tier full: N1 stays in context until its persistence is acknowledged.
        (
            24_000_012,
            nt(4, "N4\n"),
            Output::AwaitingPersistence { generation: 4 },
            at(s2, "N1\nN2\nN3\ne\nf\n"),
        ),
        (
            24_000_013,
            ack(1, 4, true),
            Output::Noted { generation: 4 },
            at(s2, "N2\nN3\nN4\nf\n"),
        ),
    ];
    // Replaying the frozen trace twice from the same initial config is identical.
    let mut finals = vec![];
    for _ in 0..2 {
        let mut a = state();
        for (i, (now, input, output, context)) in trace.iter().enumerate() {
            assert_eq!(&a.apply(*now, input.clone()).unwrap(), output, "step {i}");
            let prompt = a.prompt();
            assert_eq!(&prompt.text, context, "step {i}");
            assert_eq!(prompt.tokens, context.len() as u64, "step {i}");
        }
        finals.push(a);
    }
    assert_eq!(finals[0], finals[1]);
    assert_eq!(finals[0].notes().len(), 3);
    assert!(finals[0].pending().is_none());
}
