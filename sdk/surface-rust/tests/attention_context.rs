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
