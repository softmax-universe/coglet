use coglet_memory::recall::*;

fn memory(id: &str, text: &str, kind: Kind, witnesses: &[&str], now_ms: u64) -> NewMemory {
    NewMemory {
        id: id.into(),
        text: text.into(),
        tags: vec![],
        kind,
        weight_permille: 1000,
        writer: witnesses.first().copied().unwrap_or("system").into(),
        witnesses: witnesses.iter().map(|w| (*w).into()).collect(),
        pinned: false,
        now_ms,
    }
}
fn query(reader: &str, text: &str, seed: u64) -> Query {
    Query {
        reader: reader.into(),
        text: text.into(),
        tags: vec![],
        embedding: None,
        seed,
        limit: 4,
    }
}
fn store() -> Store {
    Store::new(Config::default()).unwrap()
}

fn names() -> std::collections::BTreeMap<String, String> {
    [("ann".to_string(), "Annie".to_string())].into()
}

#[test]
fn perspective_render_preserves_references_inside_escaped_quotes() {
    let n = names();
    // Escaped inner quotes do not close the outer quotation: {ann} stays literal.
    let text = r#"bob said "she told me \"{ann}\" and left" then {ann} left"#;
    assert_eq!(
        render(text, "bob", Some(&n)),
        r#"bob said "she told me \"{ann}\" and left" then Annie left"#
    );
    // Odd runs of backslashes (3) still escape; the quote and backslash bytes are untouched.
    let text = r#""a \\\"{ann}\\\" b" {ann}"#;
    assert_eq!(render(text, "ann", Some(&n)), r#""a \\\"{ann}\\\" b" you"#);
    // A lone escaped quote outside any quotation never opens one.
    assert_eq!(
        render(r#"x \" {ann} y"#, "bob", Some(&n)),
        r#"x \" Annie y"#
    );
}

#[test]
fn perspective_render_even_backslashes_allow_quote_delimiter() {
    let n = names();
    // Two backslashes are an escaped backslash, so the quote after them is a real delimiter.
    assert_eq!(
        render(r#"path \\"{ann}\\" {ann}"#, "bob", Some(&n)),
        r#"path \\"{ann}\\" Annie"#
    );
    assert_eq!(
        render(r#"\\\\"{ann}" {ann}"#, "bob", Some(&n)),
        r#"\\\\"{ann}" Annie"#
    );
    // Backslashes before a reference do not leak into the next quote's parity.
    assert_eq!(
        render(r#"\{ann}\"{ann}\" {ann}"#, "bob", Some(&n)),
        r#"\Annie\"Annie\" Annie"#
    );
}

#[test]
fn perspective_render_resumes_substitution_after_closing_quote() {
    let n = names();
    assert_eq!(
        render(
            r#"{ann} said "x \"{ann}\" y {ann}" then {ann}."#,
            "ann",
            Some(&n)
        ),
        r#"You said "x \"{ann}\" y {ann}" then you."#
    );
    // Unterminated quotation stays literal to the end; no-quote text is unchanged.
    assert_eq!(
        render(r#"{ann} "open \"{ann}\" {ann}"#, "bob", Some(&n)),
        r#"Annie "open \"{ann}\" {ann}"#
    );
    assert_eq!(render("no refs \\ here", "bob", None), "no refs \\ here");
}

#[test]
fn unused_episode_recall_chance_is_half_after_ten_memory_days() {
    // (1 + 19/81 * 10)^-0.5 = 0.5467: the FSRS curve's "about half" at ten days.
    let mut s = store();
    s.remember(&memory(
        "ep",
        "met bob at the gate",
        Kind::Episode,
        &["ann"],
        0,
    ))
    .unwrap();
    let chance = s.chance_ppm("ep", 10 * DAY_MS).unwrap();
    assert!((450_000..=550_000).contains(&chance), "chance {chance}");
    // A fact (stability 4 days) fades more slowly than an episode.
    s.remember(&memory(
        "fact",
        "gate code is open",
        Kind::Fact,
        &["ann"],
        0,
    ))
    .unwrap();
    assert!(s.chance_ppm("fact", 10 * DAY_MS).unwrap() > chance);
    // Forgetfulness scales memory time, and event time is the only clock.
    let mut slow = Store::new(Config {
        forgetfulness_permille: 500,
        ..Config::default()
    })
    .unwrap();
    slow.remember(&memory(
        "ep",
        "met bob at the gate",
        Kind::Episode,
        &["ann"],
        0,
    ))
    .unwrap();
    assert!((450_000..=550_000).contains(&slow.chance_ppm("ep", 20 * DAY_MS).unwrap()));
}

#[test]
fn weekly_reuse_stays_above_three_quarters() {
    let mut s = store();
    s.remember(&memory(
        "ep",
        "weekly review with the owner",
        Kind::Episode,
        &["ann"],
        0,
    ))
    .unwrap();
    let mut unused = store();
    unused
        .remember(&memory(
            "ep",
            "weekly review with the owner",
            Kind::Episode,
            &["ann"],
            0,
        ))
        .unwrap();
    for week in 1..=12u64 {
        let now = week * 7 * DAY_MS;
        if week > 2 {
            assert!(s.chance_ppm("ep", now).unwrap() > 750_000, "week {week}");
        }
        s.touch("ep", now).unwrap();
    }
    // After a long (two-week) gap the reused record still beats the unused one by far.
    let gap = (12 * 7 + 14) * DAY_MS;
    assert!(s.chance_ppm("ep", gap).unwrap() > 750_000);
    assert!(unused.chance_ppm("ep", gap).unwrap() < FADED_BELOW_PPM);
    // Stability growth saturates instead of overflowing.
    for n in 0..200u64 {
        s.touch("ep", gap + n * 365 * DAY_MS).unwrap();
    }
    assert!(s.get("ep").unwrap().stability_ms <= MAX_STABILITY_MS);
    // Pinned records never fade, and the sweep keeps them.
    let mut pin = memory(
        "promise",
        "promised the owner a report",
        Kind::Episode,
        &["ann"],
        0,
    );
    pin.pinned = true;
    unused.remember(&pin).unwrap();
    assert_eq!(unused.chance_ppm("promise", 1000 * DAY_MS), Some(PPM));
    let sweep = unused.forget_faded(gap).unwrap();
    assert_eq!(sweep.dropped, 1);
    assert!(unused.get("promise").is_some() && unused.get("ep").is_none());
}

#[test]
fn two_readers_see_one_record_in_own_person_and_leaver_keeps_only_witnessed() {
    let mut s = store();
    s.declare_group("crew", Sharing::Shared).unwrap();
    for who in ["ann", "bob", "cy"] {
        s.join("crew", who).unwrap();
    }
    s.set_name("bob", "ann", "Annie").unwrap();
    let mut m = memory(
        "m1",
        "{ann} gave {bob} the lantern and said \"{ann} is kind\"",
        Kind::Fact,
        &["ann", "bob"],
        0,
    );
    m.writer = "ann".into();
    s.remember(&m).unwrap();
    s.remember(&memory(
        "m2",
        "lantern oil is stored in the cellar",
        Kind::Fact,
        &["cy"],
        0,
    ))
    .unwrap();
    let a = s.clone().recall(&query("ann", "lantern", 1), 0).unwrap();
    let b = s.clone().recall(&query("bob", "lantern", 1), 0).unwrap();
    let a1 = a.iter().find(|h| h.id == "m1").unwrap();
    let b1 = b.iter().find(|h| h.id == "m1").unwrap();
    assert_eq!(
        a1.text,
        "You gave bob the lantern and said \"{ann} is kind\""
    );
    assert_eq!(
        b1.text,
        "Annie gave you the lantern and said \"{ann} is kind\""
    );
    assert_eq!(
        s.get("m1").unwrap().known_by.len(),
        2,
        "one record, not a copy per reader"
    );
    // Shared policy: ann sees cy's witnessed record while all are members.
    assert!(a.iter().any(|h| h.id == "m2"));
    // After cy leaves, cy keeps only what cy witnessed, and ann loses cy's.
    s.leave("crew", "cy").unwrap();
    let cy = s.clone().recall(&query("cy", "lantern", 2), 0).unwrap();
    assert_eq!(cy.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(), ["m2"]);
    let ann = s.clone().recall(&query("ann", "lantern", 2), 0).unwrap();
    assert_eq!(
        ann.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
        ["m1"]
    );
    // PerCharacter policy never shares.
    let mut p = store();
    p.declare_group("crew", Sharing::PerCharacter).unwrap();
    p.join("crew", "ann").unwrap();
    p.join("crew", "bob").unwrap();
    p.remember(&memory("m", "secret lantern plan", Kind::Fact, &["bob"], 0))
        .unwrap();
    assert!(p.recall(&query("ann", "lantern", 3), 0).unwrap().is_empty());
}

fn embed_journal() -> Vec<Op> {
    let mut ops = vec![
        Op::Remember(memory(
            "cat",
            "the cat sat on the warm mat",
            Kind::Fact,
            &["ann"],
            0,
        )),
        Op::Remember(memory(
            "car",
            "the red car needs fuel",
            Kind::Fact,
            &["ann"],
            0,
        )),
        Op::Remember(memory(
            "dog",
            "walk the dog at noon",
            Kind::Fact,
            &["ann"],
            0,
        )),
        Op::Embed {
            key: "cat".into(),
            vector: vec![1000, 100, 0],
        },
        Op::Embed {
            key: "car".into(),
            vector: vec![0, 1000, 200],
        },
        Op::Embed {
            key: "dog".into(),
            vector: vec![900, 300, 0],
        },
        Op::Embed {
            key: "q1".into(),
            vector: vec![1000, 150, 0],
        },
    ];
    let mut q = query("ann", "kitten", 7);
    q.embedding = Some("q1".into());
    ops.push(Op::Recall {
        query: q.clone(),
        now_ms: DAY_MS,
    });
    ops.push(Op::Unbidden {
        query: q,
        now_ms: 2 * DAY_MS,
    });
    ops.push(Op::ForgetFaded {
        now_ms: 30 * DAY_MS,
    });
    ops
}

#[test]
fn embedding_recall_replays_to_same_digest_with_adapter_offline() {
    let ops = embed_journal();
    let mut live = store();
    let outcomes: Vec<_> = ops.iter().map(|op| live.apply(op).unwrap()).collect();
    // Similarity alone (no shared words) ranks the closest embedding first.
    let Outcome::Hits(hits) = &outcomes[7] else {
        panic!("recall outcome")
    };
    assert_eq!(hits.first().map(|h| h.id.as_str()), Some("cat"));
    assert!(
        hits.iter().all(|h| h.id != "car"),
        "below the baseline counts for nothing"
    );
    // Replay runs the same recorded journal; no adapter exists in this process.
    let mut replay = store();
    let again: Vec<_> = ops.iter().map(|op| replay.apply(op).unwrap()).collect();
    assert_eq!(outcomes, again);
    assert_eq!(live.digest(), replay.digest());
    // Round-tripping the journal through JSON replays identically too.
    let json = serde_json::to_string(&ops).unwrap();
    let decoded: Vec<Op> = serde_json::from_str(&json).unwrap();
    let mut third = store();
    for op in &decoded {
        third.apply(op).unwrap();
    }
    assert_eq!(live.digest(), third.digest());
    // An embedding that was never recorded is refused, so replay cannot diverge.
    let mut q = query("ann", "cat", 1);
    q.embedding = Some("never-recorded".into());
    let before = replay.digest();
    assert_eq!(
        replay.apply(&Op::Recall {
            query: q,
            now_ms: 31 * DAY_MS
        }),
        Err(Error::NoEmbedding)
    );
    assert_eq!(
        replay.digest(),
        before,
        "a failed op leaves state unchanged"
    );
}

#[test]
fn unbidden_recall_is_at_most_one_with_cooldown() {
    let mut s = store();
    s.remember(&memory(
        "a",
        "the lantern hangs by the cellar door",
        Kind::Fact,
        &["ann"],
        0,
    ))
    .unwrap();
    s.remember(&memory(
        "b",
        "the lantern oil is in the cellar",
        Kind::Fact,
        &["ann"],
        0,
    ))
    .unwrap();
    let q = query("ann", "lantern cellar door", 5);
    let first = s.unbidden(&q, 1000).unwrap().expect("one volunteered");
    assert_eq!(first.id, "a");
    // Same moment: the cooldown keeps `a` out, so the other record may come, never two.
    let second = s.unbidden(&q, 2000).unwrap().map(|h| h.id);
    assert_eq!(second.as_deref(), Some("b"));
    assert_eq!(s.unbidden(&q, 3000).unwrap(), None, "both on cooldown");
    let after = s.unbidden(&q, 3000 + DAY_MS).unwrap();
    assert!(after.is_some());
    // A weak match (one shared word) is never volunteered.
    assert_eq!(
        s.unbidden(&query("ann", "door", 5), 9 * DAY_MS).unwrap(),
        None
    );
}

#[test]
fn last_seen_diff_is_told_once() {
    let mut s = store();
    assert_eq!(s.look("ann", "Chest", Some("full"), 0).unwrap(), None);
    assert_eq!(
        s.look("ann", "Chest", Some("full"), 10).unwrap(),
        None,
        "unchanged"
    );
    let diff = s
        .look("ann", "Chest", Some("empty"), 20)
        .unwrap()
        .expect("changed");
    assert_eq!(
        diff.render(),
        "Chest was full when you last saw it. Now it is empty."
    );
    assert_eq!(
        s.look("ann", "Chest", Some("empty"), 30).unwrap(),
        None,
        "told once"
    );
    // Another reader keeps its own last-seen row.
    assert_eq!(s.look("bob", "Chest", Some("empty"), 30).unwrap(), None);
    // A disappearance is told once, then the row is gone.
    let gone = s.look("ann", "Chest", None, 40).unwrap().expect("gone");
    assert_eq!(
        gone.render(),
        "Chest was empty when you last saw it. Now it is gone."
    );
    assert_eq!(s.look("ann", "Chest", None, 50).unwrap(), None);
    assert_eq!(
        s.look("ann", "Chest", Some("empty"), 5),
        Err(Error::ClockRegressed)
    );
}

#[test]
fn sweep_folds_repeats_and_bounds_are_enforced() {
    let mut s = store();
    s.remember(&memory("old", "same note", Kind::Episode, &["ann"], 0))
        .unwrap();
    s.remember(&memory("new", "same note", Kind::Episode, &["ann"], DAY_MS))
        .unwrap();
    let sweep = s.forget_faded(DAY_MS).unwrap();
    assert_eq!((sweep.folded, sweep.dropped), (1, 0));
    assert_eq!(s.len(), 1);
    assert_eq!(
        s.get("new").unwrap().known_by.len(),
        1,
        "folding preserves the equivalent witness set"
    );
    assert_eq!(
        s.remember(&memory("new", "dup", Kind::Fact, &["ann"], DAY_MS)),
        Err(Error::Duplicate)
    );
    assert!(
        s.remember(&memory("x", "", Kind::Fact, &["ann"], DAY_MS))
            .is_err()
    );
    assert_eq!(
        s.remember(&memory("early", "back in time", Kind::Fact, &["ann"], 0)),
        Err(Error::ClockRegressed)
    );
    assert!(
        Store::new(Config {
            baseline_ppm: 1_000_000,
            ..Config::default()
        })
        .is_err()
    );
}

#[test]
fn refused_last_seen_and_tag_inputs_do_not_mutate_state() {
    let mut s = store();
    let before = s.digest();
    assert!(
        s.look("ann", "box", Some(&"x".repeat(MAX_STATE_BYTES + 1)), 99)
            .is_err()
    );
    assert_eq!(s.digest(), before);
    assert_eq!(s.touch("missing", 99), Err(Error::Unknown));
    assert_eq!(s.digest(), before);
    let mut q = query("ann", "box", 1);
    q.tags = vec!["x".repeat(MAX_TAG_BYTES + 1)];
    assert!(s.recall(&q, 99).is_err());
    assert!(s.unbidden(&q, 99).is_err());
    assert_eq!(s.digest(), before);
    for n in 0..MAX_LAST_SEEN {
        s.look("ann", &format!("box{n}"), Some("full"), 0).unwrap();
    }
    let before = s.digest();
    assert_eq!(
        s.look("bob", "extra", Some("full"), 99),
        Err(Error::Limit("last seen"))
    );
    assert_eq!(s.digest(), before);
    s.look("ann", "box0", None, 0).unwrap();
    s.look("bob", "extra", Some("full"), 0).unwrap();
}

// Regression probes from the independent cold review.
#[cfg(test)]
mod probes {
    use coglet_memory::recall::*;
    fn memory(id: &str, text: &str, witness: &str, now_ms: u64) -> NewMemory {
        NewMemory {
            id: id.into(),
            text: text.into(),
            tags: vec![],
            kind: Kind::Episode,
            weight_permille: 1000,
            writer: witness.into(),
            witnesses: vec![witness.into()],
            pinned: false,
            now_ms,
        }
    }
    fn query(reader: &str, text: &str) -> Query {
        Query {
            reader: reader.into(),
            text: text.into(),
            tags: vec![],
            embedding: None,
            seed: 42,
            limit: 8,
        }
    }
    fn store() -> Store {
        Store::new(Config::default()).unwrap()
    }
    #[test]
    fn curve_and_last_seen() {
        assert!((500_000..600_000).contains(&chance_ppm(10 * DAY_MS, DAY_MS)));
        let mut s = store();
        s.remember(&memory("weekly", "apple", "ada", 0)).unwrap();
        for week in 1..=8 {
            s.touch("weekly", week * 7 * DAY_MS).unwrap();
        }
        assert!(s.chance_ppm("weekly", (56 + 90) * DAY_MS).unwrap() > 750_000);
        assert!(
            s.look("ada", "chest", Some("full"), 56 * DAY_MS)
                .unwrap()
                .is_none()
        );
        assert!(s.look("ada", "chest", None, 56 * DAY_MS).unwrap().is_some());
        assert!(s.look("ada", "chest", None, 56 * DAY_MS).unwrap().is_none());
    }
    #[test]
    fn sharing_departure_and_perspective() {
        let mut s = store();
        s.declare_group("team", Sharing::Shared).unwrap();
        s.join("team", "ada").unwrap();
        s.join("team", "bea").unwrap();
        s.set_name("bea", "ada", "A").unwrap();
        s.remember(&memory(
            "m",
            "{ada} found fruit and said \"{ada}\"",
            "ada",
            0,
        ))
        .unwrap();
        let a = s.recall(&query("ada", "fruit"), 0).unwrap();
        let b = s.recall(&query("bea", "fruit"), 0).unwrap();
        assert_eq!(a[0].text, "You found fruit and said \"{ada}\"");
        assert_eq!(b[0].text, "A found fruit and said \"{ada}\"");
        s.leave("team", "bea").unwrap();
        assert!(s.recall(&query("bea", "fruit"), 0).unwrap().is_empty());
    }
    #[test]
    fn refused_call_is_atomic() {
        let mut s = store();
        s.remember(&memory("m", "fruit", "ada", 0)).unwrap();
        let digest = s.digest();
        let mut q = query("ada", "fruit");
        q.embedding = Some("missing".into());
        assert_eq!(s.recall(&q, DAY_MS), Err(Error::NoEmbedding));
        assert_eq!(s.digest(), digest);
        s.touch("m", 0).unwrap();
    }
    #[test]
    fn boundaries_and_cooldown() {
        let mut s = store();
        s.remember(&memory(
            "m",
            &format!("ripe fruit{}", " ".repeat(MAX_TEXT_BYTES - 10)),
            "ada",
            0,
        ))
        .unwrap();
        let exact = "x".repeat(MAX_QUERY_BYTES);
        assert!(s.recall(&query("ada", &exact), 0).is_ok());
        assert!(s.recall(&query("ada", &(exact + "x")), 0).is_err());
        assert!(
            s.unbidden(&query("ada", "ripe fruit"), 0)
                .unwrap()
                .is_some()
        );
        assert!(
            s.unbidden(&query("ada", "ripe fruit"), DAY_MS - 1)
                .unwrap()
                .is_none()
        );
        assert!(
            s.unbidden(&query("ada", "ripe fruit"), DAY_MS)
                .unwrap()
                .is_some()
        );
    }
    #[test]
    fn historic_private_repeats_do_not_expand_shared_audience() {
        let mut s = store();
        s.declare_group("team", Sharing::Shared).unwrap();
        s.join("team", "ada").unwrap();
        s.join("team", "bea").unwrap();
        s.remember(&memory("m1", "fruit", "ada", 0)).unwrap();
        let mut other = memory("m2", "fruit", "bea", 1);
        other.tags = vec!["beaprivate".into()];
        s.remember(&other).unwrap();
        let mut q = query("ada", "");
        q.tags = vec!["beaprivate".into()];
        assert_eq!(s.recall(&q, 1).unwrap()[0].id, "m2");
        s.forget_faded(1).unwrap();
        s.leave("team", "ada").unwrap();
        assert!(
            s.recall(&q, 1).unwrap().is_empty(),
            "leaver can still recall Bea's unwitnessed tag"
        );
    }
    #[test]
    fn replay_from_embedding_operations() {
        let mut q = query("ada", "");
        q.embedding = Some("ranking".into());
        let ops = [
            Op::Remember(memory("match", "fruit", "ada", 0)),
            Op::Remember(memory("other", "vegetable", "ada", 0)),
            Op::Embed {
                key: "match".into(),
                vector: vec![16384, 0],
            },
            Op::Embed {
                key: "other".into(),
                vector: vec![0, 16384],
            },
            Op::Embed {
                key: "ranking".into(),
                vector: vec![16384, 0],
            },
            Op::Recall {
                query: q,
                now_ms: 0,
            },
        ];
        let mut live = store();
        let mut offline = store();
        for op in ops {
            let result = live.apply(&op).unwrap();
            assert_eq!(result, offline.apply(&op).unwrap());
            if let Outcome::Hits(hits) = result {
                assert_eq!(
                    hits.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
                    ["match"]
                );
            }
        }
        assert_eq!(live.digest(), offline.digest());
    }

    #[test]
    fn cooldown_survives_folding() {
        let mut s = store();
        let mut m = memory("m1", "ripe fruit", "ada", 0);
        m.pinned = true;
        s.remember(&m).unwrap();
        let q = query("ada", "ripe fruit");
        assert!(s.unbidden(&q, 0).unwrap().is_some());
        m.id = "m2".into();
        m.now_ms = 1;
        s.remember(&m).unwrap();
        assert_eq!(s.forget_faded(1).unwrap().folded, 1);
        assert!(s.unbidden(&q, 1).unwrap().is_none());
    }
    #[test]
    fn score_order_among_successful_draws() {
        let mut s = store();
        s.remember(&memory("old", "ripe fruit", "ada", 0)).unwrap();
        s.remember(&memory("new", "fruit", "ada", 30 * DAY_MS))
            .unwrap();
        let hits = (0..100)
            .find_map(|seed| {
                let mut fresh = s.clone();
                let mut q = query("ada", "ripe fruit");
                q.seed = seed;
                let hits = fresh.recall(&q, 30 * DAY_MS).unwrap();
                (hits.len() == 2).then_some(hits)
            })
            .expect("both candidates survive some deterministic draws");
        assert!(hits[0].score >= hits[1].score, "{hits:?}");
    }
    #[test]
    fn absent_things_do_not_create_unbounded_reader_rows() {
        let mut s = store();
        for n in 0..MAX_LAST_SEEN + 1 {
            assert!(
                s.look(&format!("reader{n}"), "chest", None, 0)
                    .unwrap()
                    .is_none()
            );
        }
        assert_eq!(s.digest(), store().digest());
    }
    #[test]
    fn tag_bounds_apply_to_actual_terms() {
        let mut s = store();
        let mut m = memory("m", "ripe fruit", "ada", 0);
        m.tags = vec![
            (0..MAX_TAGS + 1)
                .map(|n| format!("tag{n}"))
                .collect::<Vec<_>>()
                .join(" "),
        ];
        assert!(s.remember(&m).is_err());
    }

    #[test]
    fn cosine_below_baseline_is_excluded_even_for_small_vectors() {
        let mut s = Store::new(Config {
            baseline_ppm: 950_000,
            ..Config::default()
        })
        .unwrap();
        s.remember(&memory("m", "fruit", "ada", 0)).unwrap();
        s.record_embedding("m", &[1, 1]).unwrap();
        s.record_embedding("q", &[1, 2]).unwrap();
        let mut q = query("ada", "");
        q.embedding = Some("q".into());
        assert!(
            s.recall(&q, 0).unwrap().is_empty(),
            "3/sqrt(10) is below 0.95"
        );
    }
}
