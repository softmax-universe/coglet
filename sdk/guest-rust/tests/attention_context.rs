use coglet_guest_rust::attention_context::*;

fn f(text: &str, tokens: u64) -> Fragment {
    Fragment {
        text: text.into(),
        tokens,
    }
}
fn new(limits: Limits) -> AttentionContext {
    AttentionContext::new(&limits, &f("system\n", 2), &f("present\n", 3)).unwrap()
}
fn event(id: u64, text: &str, tokens: u64) -> Operation {
    Operation::Event {
        id,
        fragment: f(text, tokens),
    }
}
fn note(id: u64, from: u64, through: u64, text: &str, tokens: u64) -> Operation {
    Operation::Note(Note {
        id,
        from_us: from,
        through_us: through,
        fragment: f(text, tokens),
    })
}
fn refuse(c: &mut AttentionContext, at: u64, op: Operation, expected: Error) {
    let before = c.clone();
    let input = op.clone();
    assert_eq!(c.apply(at, &op), Err(expected));
    assert_eq!(*c, before);
    assert_eq!(op, input);
}

#[test]
fn two_hour_session_and_recorded_replay_are_identical_and_bounded() {
    let limits = Limits {
        recent_us: 24_000_000,
        recent_count: 12,
        note_count: 3,
        recent_bytes: 80,
        recent_tokens: 16,
        note_bytes: 40,
        note_tokens: 12,
    };
    let mut live = new(limits.clone());
    let mut replay = new(limits.clone());
    let mut evictions = 0;
    let mut notes = 0;
    // Frozen scripted logical operations; no provider, wall clock, or tokenizer.
    for second in 0..=7200u64 {
        let at = second * 1_000_000;
        let mut operations = vec![event(second + 1, "event\n", 2)];
        if second % 17 == 0 {
            notes += 1;
            operations.push(note(notes, at.saturating_sub(17_000_000), at, "goal\n", 3));
        }
        if second % 31 == 0 {
            operations.push(Operation::Presence(f("here\n", 2)));
        }
        for operation in operations {
            let outcome = live.apply(at, &operation).unwrap();
            evictions += outcome.evicted_notes.len();
            assert_eq!(outcome, replay.apply(at, &operation).unwrap());
            assert_eq!(live.context(), replay.context());
            assert!(live.recent().len() <= limits.recent_count);
            assert!(live.notes().len() <= limits.note_count);
            assert!(
                live.recent()
                    .iter()
                    .all(|e| at - e.at_us <= limits.recent_us)
            );
            assert!(
                live.recent().iter().map(|e| e.fragment.tokens).sum::<u64>()
                    <= limits.recent_tokens
            );
            assert!(
                live.notes().iter().map(|e| e.fragment.tokens).sum::<u64>() <= limits.note_tokens
            );
            assert!(live.context().text.len() <= 7 + 8 + limits.note_bytes + limits.recent_bytes);
            assert!(live.context().tokens <= 5 + limits.note_tokens + limits.recent_tokens);
        }
    }
    assert!(evictions > 400);
    assert_eq!(live.logical_us(), 7_200_000_000);
}

#[test]
fn caps_and_inclusive_time_boundary_evict_oldest_first() {
    let mut c = new(Limits {
        recent_count: 2,
        recent_us: 10,
        recent_bytes: 8,
        recent_tokens: 4,
        ..Limits::default()
    });
    c.apply(0, &event(1, "a", 1)).unwrap();
    c.apply(10, &event(2, "b", 1)).unwrap();
    assert_eq!(c.recent().len(), 2); // inclusive TTL
    c.apply(10, &event(3, "c", 1)).unwrap();
    assert_eq!(c.recent().iter().map(|e| e.id).collect::<Vec<_>>(), [2, 3]);
    c.apply(11, &event(4, "d", 4)).unwrap(); // token cap
    assert_eq!(c.recent().len(), 1);
    c.apply(11, &event(5, "12345678", 1)).unwrap(); // byte cap
    assert_eq!(c.recent().iter().map(|e| e.id).collect::<Vec<_>>(), [5]);
    c.apply(21, &Operation::Advance).unwrap();
    assert_eq!(c.recent().len(), 1);
    c.apply(22, &Operation::Advance).unwrap();
    assert!(c.recent().is_empty());
    refuse(&mut c, 23, event(1, "reused", 1), Error::InvalidIdentity);
}

#[test]
fn note_append_resets_recent_and_returns_all_evictions_in_order() {
    let mut c = new(Limits {
        note_count: 3,
        note_bytes: 8,
        note_tokens: 4,
        ..Limits::default()
    });
    for id in 1..=3 {
        c.apply(id, &note(id, 0, id, "a", 1)).unwrap();
    }
    c.apply(4, &event(1, "new", 1)).unwrap();
    let out = c.apply(4, &note(4, 0, 4, "full", 4)).unwrap();
    assert_eq!(
        out.evicted_notes.iter().map(|n| n.id).collect::<Vec<_>>(),
        [1, 2, 3]
    );
    assert!(c.recent().is_empty());
    assert_eq!(
        c.context(),
        Context {
            text: "system\npresent\nfull".into(),
            tokens: 9
        }
    );
    c.apply(5, &event(2, "raw", 1)).unwrap();
    c.apply(5, &note(5, 5, 5, "b", 1)).unwrap();
    assert!(c.recent().is_empty());
    refuse(&mut c, 6, note(1, 0, 6, "old", 1), Error::InvalidIdentity);
    // Byte cap, independent of token count.
    c.apply(6, &note(6, 0, 6, "12345678", 1)).unwrap();
    assert_eq!(c.notes().len(), 1);
}

#[test]
fn note_count_cap_and_reset_without_eviction() {
    let mut c = new(Limits {
        note_count: 2,
        ..Limits::default()
    });
    c.apply(0, &event(1, "raw", 1)).unwrap();
    assert!(
        c.apply(0, &note(1, 0, 0, "one", 1))
            .unwrap()
            .evicted_notes
            .is_empty()
    );
    assert!(c.recent().is_empty());
    c.apply(1, &note(2, 0, 1, "two", 1)).unwrap();
    let out = c.apply(2, &note(3, 0, 2, "three", 1)).unwrap();
    assert_eq!(out.evicted_notes[0].id, 1);
    assert_eq!(c.notes().iter().map(|n| n.id).collect::<Vec<_>>(), [2, 3]);
}

#[test]
fn refusals_preserve_time_expiry_inputs_and_all_state() {
    let mut c = new(Limits {
        recent_us: 2,
        recent_bytes: 5,
        note_bytes: 5,
        ..Limits::default()
    });
    c.apply(5, &event(1, "raw", 1)).unwrap();
    c.apply(5, &note(1, 0, 5, "note", 1)).unwrap();
    c.apply(5, &event(2, "raw", 1)).unwrap();
    refuse(&mut c, 4, Operation::Advance, Error::TimeReversed);
    for id in [0, 1, 2] {
        refuse(&mut c, 100, event(id, "ok", 1), Error::InvalidIdentity);
    }
    for id in [0, 1] {
        refuse(&mut c, 100, note(id, 0, 1, "ok", 1), Error::InvalidIdentity);
    }
    refuse(&mut c, 100, note(2, 9, 8, "ok", 1), Error::InvalidRange);
    refuse(&mut c, 100, note(2, 0, 101, "ok", 1), Error::InvalidRange);
    refuse(&mut c, 100, event(3, "123456", 1), Error::LimitExceeded);
    refuse(
        &mut c,
        100,
        note(2, 0, 100, "123456", 1),
        Error::LimitExceeded,
    );
    for bad in [
        f("", 1),
        f("ok", 0),
        f("ok", u64::MAX),
        f(&"x".repeat(8193), 1),
    ] {
        refuse(
            &mut c,
            100,
            Operation::Presence(bad.clone()),
            Error::InvalidFragment,
        );
        refuse(
            &mut c,
            100,
            Operation::Event {
                id: 3,
                fragment: bad.clone(),
            },
            Error::InvalidFragment,
        );
        refuse(
            &mut c,
            100,
            Operation::Note(Note {
                id: 2,
                from_us: 0,
                through_us: 100,
                fragment: bad,
            }),
            Error::InvalidFragment,
        );
    }
    assert_eq!(c.recent().len(), 1);
    assert_eq!(c.logical_us(), 5);
}

#[test]
fn exact_and_over_limit_utf8_bytes_and_tokens() {
    let mut c = new(Limits {
        recent_bytes: 4,
        recent_tokens: 4,
        note_bytes: 4,
        note_tokens: 4,
        ..Limits::default()
    });
    c.apply(0, &event(1, "éé", 4)).unwrap();
    refuse(&mut c, 1, event(2, "ééa", 4), Error::LimitExceeded);
    refuse(&mut c, 1, event(2, "é", 5), Error::LimitExceeded);
    c.apply(1, &note(1, 0, 1, "éé", 4)).unwrap();
    refuse(&mut c, 2, note(2, 0, 2, "ééa", 4), Error::LimitExceeded);
    refuse(&mut c, 2, note(2, 0, 2, "é", 5), Error::LimitExceeded);
    c.apply(2, &Operation::Presence(f(&"é".repeat(4096), 8192)))
        .unwrap();
    refuse(
        &mut c,
        3,
        Operation::Presence(f(&"é".repeat(4097), 8192)),
        Error::InvalidFragment,
    );
    let mut largest = new(Limits::default());
    for id in 1..=4 {
        largest
            .apply(0, &event(id, &"x".repeat(8192), 8192))
            .unwrap();
    }
    assert_eq!(largest.recent().len(), 4);
    assert_eq!(largest.context().tokens, 32773);
}

#[test]
fn invalid_limits_are_refused_without_mutating_constructor_inputs() {
    let valid = Limits::default();
    let bad = [
        Limits {
            recent_us: 0,
            ..valid.clone()
        },
        Limits {
            recent_us: u64::MAX,
            ..valid.clone()
        },
        Limits {
            recent_count: usize::MAX,
            ..valid.clone()
        },
        Limits {
            note_count: 0,
            ..valid.clone()
        },
        Limits {
            note_count: 33,
            ..valid.clone()
        },
        Limits {
            recent_bytes: usize::MAX,
            ..valid.clone()
        },
        Limits {
            recent_tokens: u64::MAX,
            ..valid.clone()
        },
        Limits {
            note_bytes: 0,
            ..valid.clone()
        },
        Limits {
            note_tokens: u64::MAX,
            ..valid
        },
    ];
    for limits in bad {
        let before = limits.clone();
        let prefix = f("prefix", 1);
        assert_eq!(
            AttentionContext::new(&limits, &prefix, &prefix),
            Err(Error::InvalidLimits)
        );
        assert_eq!(limits, before);
        assert_eq!(prefix, f("prefix", 1));
    }
    assert_eq!(
        AttentionContext::new(&Limits::default(), &f("x", u64::MAX), &f("p", 1)),
        Err(Error::InvalidFragment)
    );
}

#[test]
fn max_logical_time_and_identity_do_not_wrap() {
    let mut c = new(Limits::default());
    c.apply(u64::MAX, &event(u64::MAX, "last", 1)).unwrap();
    c.apply(u64::MAX, &note(u64::MAX, 0, u64::MAX, "last", 1))
        .unwrap();
    refuse(
        &mut c,
        u64::MAX,
        event(u64::MAX, "again", 1),
        Error::InvalidIdentity,
    );
    refuse(
        &mut c,
        u64::MAX,
        note(u64::MAX, 0, u64::MAX, "again", 1),
        Error::InvalidIdentity,
    );
    refuse(&mut c, 0, Operation::Advance, Error::TimeReversed);
    assert_eq!(c.context().tokens, 6);
}
