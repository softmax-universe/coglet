use coglet_memory::sleep::*;

fn dependency(scope: &str) -> Dependency {
    Dependency::new("source", 1, "owner", scope).unwrap()
}
fn entry(text: &str, scope: &str) -> Entry {
    Entry::new(text, vec![dependency(scope)]).unwrap()
}
fn cut(step: u64, entries: Vec<Entry>) -> Cut {
    let deps = entries
        .iter()
        .flat_map(|e| e.dependencies().iter().cloned())
        .collect();
    Cut::new(step, deps, entries).unwrap()
}

#[test]
fn sleep_respects_byte_char_ask_budgets_and_step_spacing() {
    let entries = (0..64)
        .map(|n| entry(&format!("{n}{}", "界".repeat(20_000)), "a"))
        .collect();
    let snapshot = cut(200, entries);
    let mut sleep = Sleep::new(0);
    assert_eq!(sleep.run(&cut(199, vec![]), true, &[]), Err(Error::NotDue));
    assert_eq!(sleep.run(&snapshot, false, &[]), Err(Error::NotDue));
    let asks: Vec<_> = (0..3)
        .map(|n| {
            Ask::new(
                AskKind::ReviewPolicy,
                format!("goal-{n}"),
                "review evidence",
            )
            .unwrap()
        })
        .collect();
    let before = snapshot.clone();
    let output = sleep.run(&snapshot, true, &asks).unwrap();
    assert_eq!(snapshot, before);
    assert!(serde_json::to_vec(output.kept()).unwrap().len() <= MAX_KEPT_BYTES);
    assert!(serde_json::to_vec(output.kept()).unwrap().len() > MAX_KEPT_BYTES / 2);
    assert!(
        output.kept().len() < 64,
        "the byte cap actually discarded records"
    );
    assert!(
        serde_json::to_string(output.account())
            .unwrap()
            .chars()
            .count()
            <= MAX_ACCOUNT_CHARS
    );
    assert_eq!(output.account().asks().len(), MAX_ASKS);
    assert_eq!(sleep.run(&snapshot, true, &[]), Err(Error::NotDue));
    assert_eq!(sleep.run(&cut(399, vec![]), true, &[]), Err(Error::NotDue));
    assert_eq!(
        sleep.run(&cut(400, vec![]), true, &vec![asks[0].clone(); 4]),
        Err(Error::Limit("asks"))
    );
    assert_eq!(
        sleep.last_step(),
        200,
        "failed sleep cannot advance checkpoint"
    );
    assert!(sleep.run(&cut(400, vec![]), true, &[]).is_ok());
    assert_eq!(
        sleep.run(&cut(399, vec![]), true, &[]),
        Err(Error::ClockRegressed)
    );
    assert!(sleep.run(&cut(20_400, vec![]), false, &[]).is_ok());
}

#[test]
fn merging_two_scopes_never_produces_an_untainted_or_single_scope_record() {
    let snapshot = cut(200, vec![entry("same fact", "a"), entry("same fact", "b")]);
    let output = Sleep::new(0).run(&snapshot, true, &[]).unwrap();
    assert_eq!(output.kept().len(), 1, "equal text consolidates");
    assert_eq!(output.kept()[0].dependencies().len(), 2);
    assert_eq!(output.account().records()[0].dependencies().len(), 2);
    assert_eq!(output.account().dependencies().len(), 2);
    assert_ne!(output.kept()[0].dependencies(), &[dependency("a")]);
    assert!(Cut::new(200, vec![dependency("a")], vec![entry("foreign", "b")]).is_err());
}

#[test]
fn full_target_union_survives_omission_empty_cuts_and_asks() {
    let mut sleep = Sleep::new(0);
    let first = Cut::new(
        200,
        vec![dependency("a"), dependency("b")],
        vec![entry("only a selected", "a")],
    )
    .unwrap();
    let ask = Ask::new(AskKind::LookWider, "goal", "inspect").unwrap();
    let output = sleep.run(&first, true, &[ask]).unwrap();
    assert_eq!(output.account().asks()[0].dependencies().len(), 2);
    assert_eq!(output.kept()[0].dependencies().len(), 2);
    let empty = sleep.run(&cut(400, vec![]), true, &[]).unwrap();
    assert_eq!(
        empty.account().dependencies().len(),
        2,
        "deletion cannot narrow target custody"
    );
}

#[test]
fn invalid_and_oversized_snapshots_and_asks_refuse() {
    assert!(Dependency::new("", 1, "owner", "scope").is_err());
    assert!(Dependency::new("source", 0, "owner", "scope").is_err());
    assert!(Entry::new("unknown", vec![]).is_err());
    assert!(Entry::new("x".repeat(MAX_ENTRY_BYTES + 1), vec![dependency("a")]).is_err());
    assert!(Ask::new(AskKind::ReviewMemory, "goal", "x".repeat(MAX_ASK_CHARS + 1)).is_err());
    assert!(
        Cut::new(
            200,
            vec![dependency("a")],
            vec![entry("x", "a"); MAX_ENTRIES + 1]
        )
        .is_err()
    );
    let many = vec![entry(&"x".repeat(MAX_ENTRY_BYTES), "a"); 65];
    assert!(Cut::new(200, vec![dependency("a")], many).is_err());
}

#[test]
fn consolidation_is_deterministic_newest_first_and_counts_json_escaping() {
    let snapshot = cut(
        200,
        vec![entry("old", "a"), entry("new\n\"", "a"), entry("old", "a")],
    );
    let a = Sleep::new(0).run(&snapshot, true, &[]).unwrap();
    let b = Sleep::new(0).run(&snapshot, true, &[]).unwrap();
    assert_eq!(a, b);
    assert_eq!(a.kept()[0].text(), "old");
    assert_eq!(a.kept()[1].text(), "new\n\"");
    assert_eq!(a.account().records(), a.kept());
}

#[test]
fn account_character_cap_counts_metadata_multibyte_text_and_escaping() {
    let entries = (0..30)
        .map(|n| entry(&format!("{n}{}", "界\n\"".repeat(250)), "a"))
        .collect();
    let output = Sleep::new(0).run(&cut(200, entries), true, &[]).unwrap();
    let encoded = serde_json::to_string(output.account()).unwrap();
    assert!(encoded.chars().count() <= MAX_ACCOUNT_CHARS);
    assert!(
        encoded.len() > encoded.chars().count(),
        "char ceiling is not a byte ceiling"
    );
    assert!(!output.account().records().is_empty());
    assert!(output.account().records().len() < output.kept().len());
}

#[test]
fn metadata_over_budget_refuses_without_narrowing_or_advancing() {
    let deps: Vec<_> = (0..100)
        .map(|n| {
            Dependency::new(format!("source-{n}"), 1, "o".repeat(128), "s".repeat(128)).unwrap()
        })
        .collect();
    let snapshot = Cut::new(200, deps, vec![]).unwrap();
    let mut sleep = Sleep::new(0);
    let before = sleep.clone();
    assert_eq!(
        sleep.run(&snapshot, true, &[]),
        Err(Error::Limit("account chars"))
    );
    assert_eq!(sleep, before);
    let too_many: Vec<_> = (0..=MAX_DEPENDENCIES)
        .map(|n| dependency(&format!("scope-{n}")))
        .collect();
    assert_eq!(
        Cut::new(200, too_many, vec![]),
        Err(Error::Limit("dependencies"))
    );
}

#[test]
fn generations_owners_and_previous_cuts_all_remain_in_union() {
    let mut sleep = Sleep::new(0);
    sleep
        .run(&cut(200, vec![entry("old", "a")]), true, &[])
        .unwrap();
    let newer = Dependency::new("source", 2, "owner", "a").unwrap();
    let foreign = Dependency::new("other-source", 1, "another-owner", "a").unwrap();
    let next = Cut::new(400, vec![newer, foreign], vec![]).unwrap();
    let output = sleep.run(&next, true, &[]).unwrap();
    assert_eq!(output.account().dependencies().len(), 3);
    assert!(output.account().dependencies().contains(&dependency("a")));
    let last = Cut::new(u64::MAX, vec![], vec![]).unwrap();
    assert!(sleep.run(&last, false, &[]).is_ok());
    assert_eq!(sleep.due(u64::MAX, true), Ok(false));
}
