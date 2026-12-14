use coglet_memory::recall::*;

fn store() -> Store {
    Store::new(Config::default()).unwrap()
}

fn memory(id: &str, writer: &str) -> NewMemory {
    NewMemory {
        id: id.into(),
        text: "{ann} gave {bob} the lantern and said \"{ann}\"".into(),
        tags: vec![],
        kind: Kind::Episode,
        weight_permille: 1000,
        writer: writer.into(),
        witnesses: vec![],
        pinned: false,
        now_ms: 0,
    }
}

fn recall(reader: &str) -> Op {
    Op::Recall {
        query: Query {
            reader: reader.into(),
            text: "lantern".into(),
            tags: vec![],
            embedding: None,
            seed: 1,
            limit: MAX_HITS,
        },
        now_ms: 0,
    }
}

fn look(reader: &str, now: Option<&str>, now_ms: u64) -> Op {
    Op::Look {
        reader: reader.into(),
        thing: "Chest".into(),
        now: now.map(str::to_owned),
        now_ms,
    }
}

// Compare operations to the original construction/mutation APIs too: two replay
// runs alone could agree while both silently omit a group, name or observation.
fn direct(s: &mut Store, op: &Op) -> Outcome {
    match op {
        Op::Remember(m) => s.remember(m).map(|()| Outcome::Done),
        Op::Embed { key, vector } => s.record_embedding(key, vector).map(|()| Outcome::Done),
        Op::Recall { query, now_ms } => s.recall(query, *now_ms).map(Outcome::Hits),
        Op::Unbidden { query, now_ms } => s
            .unbidden(query, *now_ms)
            .map(|h| Outcome::Hits(h.into_iter().collect())),
        Op::ForgetFaded { now_ms } => s.forget_faded(*now_ms).map(Outcome::Swept),
        Op::Touch { id, now_ms } => s.touch(id, *now_ms).map(|()| Outcome::Done),
        Op::DeclareGroup { name, sharing } => {
            s.declare_group(name, *sharing).map(|()| Outcome::Done)
        }
        Op::Join { group, member } => s.join(group, member).map(|()| Outcome::Done),
        Op::Leave { group, member } => s.leave(group, member).map(|()| Outcome::Done),
        Op::SetName {
            reader,
            subject,
            name,
        } => s.set_name(reader, subject, name).map(|()| Outcome::Done),
        Op::Look {
            reader,
            thing,
            now,
            now_ms,
        } => s
            .look(reader, thing, now.as_deref(), *now_ms)
            .map(Outcome::Diff),
    }
    .unwrap()
}

#[test]
fn complete_json_journal_reconstructs_perspectives_departure_and_observations() {
    let mut ops = vec![Op::DeclareGroup {
        name: "crew".into(),
        sharing: Sharing::Shared,
    }];
    for member in ["ann", "bob", "cy"] {
        ops.push(Op::Join {
            group: "crew".into(),
            member: member.into(),
        });
    }
    ops.extend([
        Op::SetName {
            reader: "bob".into(),
            subject: "ann".into(),
            name: "Annie".into(),
        },
        Op::Remember(memory("ann-note", "ann")),
        Op::Remember(memory("cy-note", "cy")),
        recall("ann"),
        recall("bob"),
        Op::Leave {
            group: "crew".into(),
            member: "cy".into(),
        },
        recall("cy"),
        recall("ann"),
        Op::DeclareGroup {
            name: "crew".into(),
            sharing: Sharing::PerCharacter,
        },
        recall("bob"),
        Op::DeclareGroup {
            name: "crew".into(),
            sharing: Sharing::Shared,
        },
        Op::SetName {
            reader: "bob".into(),
            subject: "ann".into(),
            name: "Ann".into(),
        },
        recall("bob"),
        look("ann", Some("full"), 0),
        look("ann", Some("full"), 10),
        look("bob", Some("locked"), 10),
        look("ann", Some("empty"), 20),
        look("ann", Some("empty"), 30),
        look("bob", Some("empty"), 30),
        look("ann", None, 40),
        look("ann", None, 50),
        look("ann", Some("refilled"), 60),
        Op::Touch {
            id: "ann-note".into(),
            now_ms: 7 * DAY_MS,
        },
    ]);
    let decoded: Vec<Op> = serde_json::from_str(&serde_json::to_string(&ops).unwrap()).unwrap();
    assert_eq!(decoded, ops);
    let (mut live, mut replay, mut original) = (store(), store(), store());
    let mut outcomes = vec![];
    for (op, decoded) in ops.iter().zip(&decoded) {
        let expected = direct(&mut original, op);
        let outcome = live.apply(op).unwrap();
        assert_eq!(outcome, expected, "{op:?}");
        assert_eq!(replay.apply(decoded).unwrap(), outcome, "{op:?}");
        assert_eq!(live.digest(), original.digest(), "{op:?}");
        assert_eq!(replay.digest(), original.digest(), "{op:?}");
        outcomes.push(outcome);
    }
    let hits = |index| match &outcomes[index] {
        Outcome::Hits(hits) => hits.as_slice(),
        other => panic!("expected hits, got {other:?}"),
    };
    assert_eq!(hits(7).len(), 2);
    assert_eq!(
        hits(7)[0].text,
        "You gave bob the lantern and said \"{ann}\""
    );
    assert_eq!(
        hits(8)[0].text,
        "Annie gave you the lantern and said \"{ann}\""
    );
    assert_eq!(
        hits(10).iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
        ["cy-note"]
    );
    assert_eq!(
        hits(11).iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
        ["ann-note"]
    );
    assert!(
        hits(13).is_empty(),
        "per-character replacement stops sharing"
    );
    assert_eq!(
        hits(16)[0].text,
        "Ann gave you the lantern and said \"{ann}\""
    );
    for index in [17, 18, 19, 21, 24, 25] {
        assert_eq!(outcomes[index], Outcome::Diff(None));
    }
    for (index, was, now) in [
        (20, "full", Some("empty")),
        (22, "locked", Some("empty")),
        (23, "empty", None),
    ] {
        assert_eq!(
            outcomes[index],
            Outcome::Diff(Some(Diff {
                thing: "Chest".into(),
                was: was.into(),
                now: now.map(str::to_owned),
            }))
        );
    }
    let m = live.get("ann-note").unwrap();
    assert_eq!(
        m.known_by.iter().map(String::as_str).collect::<Vec<_>>(),
        ["ann"]
    );
    assert_eq!(m.last_used_ms, 7 * DAY_MS);
    assert!(
        m.stability_ms > DAY_MS,
        "explicit touch grows faded stability"
    );
}

#[test]
fn explicit_touch_matches_existing_growth_without_a_recall() {
    let mut s = store();
    s.apply(&Op::Remember(memory("note", "ann"))).unwrap();
    let chance = s.chance_ppm("note", 7 * DAY_MS).unwrap();
    let expected =
        u128::from(DAY_MS) * (u128::from(PPM) + 15 * u128::from(PPM - chance)) / u128::from(PPM);
    assert_eq!(
        s.apply(&Op::Touch {
            id: "note".into(),
            now_ms: 7 * DAY_MS
        }),
        Ok(Outcome::Done)
    );
    let m = s.get("note").unwrap();
    assert_eq!(u128::from(m.stability_ms), expected);
    assert_eq!(m.uses, 1);
    assert_eq!(m.last_used_ms, 7 * DAY_MS);
    assert_eq!(m.last_unbidden_ms, None);
}

fn refused(s: &mut Store, op: Op, error: Error) {
    let before = s.digest();
    let decoded: Op = serde_json::from_str(&serde_json::to_string(&op).unwrap()).unwrap();
    assert_eq!(s.apply(&decoded), Err(error), "{op:?}");
    assert_eq!(s.digest(), before, "failed op changed state: {op:?}");
}

#[test]
fn invalid_inputs_and_regressed_observations_preserve_digest() {
    let mut s = store();
    s.apply(&Op::DeclareGroup {
        name: "crew".into(),
        sharing: Sharing::Shared,
    })
    .unwrap();
    s.apply(&Op::Remember(memory("note", "ann"))).unwrap();
    s.apply(&look("ann", Some("full"), 100)).unwrap();
    refused(
        &mut s,
        Op::DeclareGroup {
            name: "".into(),
            sharing: Sharing::Shared,
        },
        Error::Invalid("group"),
    );
    refused(
        &mut s,
        Op::Join {
            group: "crew".into(),
            member: "\n".into(),
        },
        Error::Invalid("member"),
    );
    for op in [
        Op::Join {
            group: "missing".into(),
            member: "ann".into(),
        },
        Op::Leave {
            group: "missing".into(),
            member: "ann".into(),
        },
    ] {
        refused(&mut s, op, Error::Unknown);
    }
    for (reader, subject, name, field) in [
        ("", "ann", "Ann", "reader"),
        ("bob", "", "Ann", "subject"),
        ("bob", "ann", "", "name"),
    ] {
        refused(
            &mut s,
            Op::SetName {
                reader: reader.into(),
                subject: subject.into(),
                name: name.into(),
            },
            Error::Invalid(field),
        );
    }
    refused(
        &mut s,
        look("", Some("empty"), 200),
        Error::Invalid("reader"),
    );
    refused(
        &mut s,
        Op::Look {
            reader: "ann".into(),
            thing: "".into(),
            now: None,
            now_ms: 200,
        },
        Error::Invalid("thing"),
    );
    refused(
        &mut s,
        look("ann", Some(&"x".repeat(MAX_STATE_BYTES + 1)), 200),
        Error::Limit("last seen state"),
    );
    for now in [Some("full"), Some("empty"), None] {
        refused(&mut s, look("ann", now, 99), Error::ClockRegressed);
    }
    refused(&mut s, look("new-reader", None, 99), Error::ClockRegressed);
    refused(
        &mut s,
        Op::Touch {
            id: "missing".into(),
            now_ms: 200,
        },
        Error::Unknown,
    );
    refused(
        &mut s,
        Op::Touch {
            id: "note".into(),
            now_ms: 99,
        },
        Error::ClockRegressed,
    );
    assert_eq!(
        s.apply(&look("ann", Some("empty"), 100)),
        Ok(Outcome::Diff(Some(Diff {
            thing: "Chest".into(),
            was: "full".into(),
            now: Some("empty".into()),
        })))
    );
}

#[test]
fn capacity_refusals_are_atomic_and_existing_rows_remain_updatable() {
    let mut s = store();
    for n in 0..MAX_GROUPS {
        s.declare_group(&format!("g{n}"), Sharing::Shared).unwrap();
    }
    refused(
        &mut s,
        Op::DeclareGroup {
            name: "extra".into(),
            sharing: Sharing::Shared,
        },
        Error::Limit("groups"),
    );
    s.apply(&Op::DeclareGroup {
        name: "g0".into(),
        sharing: Sharing::PerCharacter,
    })
    .unwrap();
    for n in 0..MAX_READERS {
        s.join("g0", &format!("r{n}")).unwrap();
    }
    refused(
        &mut s,
        Op::Join {
            group: "g0".into(),
            member: "extra".into(),
        },
        Error::Limit("members"),
    );
    s.apply(&Op::Join {
        group: "g0".into(),
        member: "r0".into(),
    })
    .unwrap();
    s.apply(&Op::Leave {
        group: "g0".into(),
        member: "r0".into(),
    })
    .unwrap();
    s.apply(&Op::Join {
        group: "g0".into(),
        member: "extra".into(),
    })
    .unwrap();
    for n in 0..MAX_NAMES {
        s.set_name("ann", &format!("s{n}"), "name").unwrap();
    }
    refused(
        &mut s,
        Op::SetName {
            reader: "bob".into(),
            subject: "extra".into(),
            name: "name".into(),
        },
        Error::Limit("names"),
    );
    s.apply(&Op::SetName {
        reader: "ann".into(),
        subject: "s0".into(),
        name: "new name".into(),
    })
    .unwrap();
    for n in 0..MAX_LAST_SEEN {
        s.look("ann", &format!("t{n}"), Some("full"), 0).unwrap();
    }
    refused(
        &mut s,
        look("bob", Some("full"), 10),
        Error::Limit("last seen"),
    );
    s.apply(&Op::Look {
        reader: "ann".into(),
        thing: "t0".into(),
        now: Some("x".repeat(MAX_STATE_BYTES)),
        now_ms: 0,
    })
    .unwrap();
    s.apply(&Op::Look {
        reader: "ann".into(),
        thing: "t0".into(),
        now: None,
        now_ms: 0,
    })
    .unwrap();
    s.apply(&look("bob", Some("full"), 0)).unwrap();
}
