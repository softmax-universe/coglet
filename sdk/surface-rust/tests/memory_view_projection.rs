use coglet_surface_rust::memory_view_projection::*;

fn record(id: &str, writer: &str, witnesses: &[&str]) -> MemoryViewRecord {
    MemoryViewRecord {
        id: id.into(),
        writer_id: writer.into(),
        witness_ids: witnesses.iter().map(|s| (*s).into()).collect(),
    }
}
fn group(id: &str, sharing: Sharing, members: &[&str]) -> MemoryViewGroup {
    MemoryViewGroup {
        id: id.into(),
        sharing,
        member_ids: members.iter().map(|s| (*s).into()).collect(),
    }
}
fn snapshot() -> Vec<MemoryViewRecord> {
    vec![
        record("m1", "ann", &["ann", "bob"]),
        record("m2", "cy", &[]),
    ]
}

#[test]
fn shared_departure_retains_only_witnessed_without_mutation() {
    let records = snapshot();
    let groups = vec![group("crew", Sharing::Shared, &["ann", "bob", "cy"])];
    let original = (records.clone(), groups.clone());
    for reader in ["ann", "bob", "cy"] {
        assert_eq!(project(&records, reader, &groups).unwrap(), ["m1", "m2"]);
    }
    let departed = [group("crew", Sharing::Shared, &["ann", "bob"])];
    for reader in ["ann", "bob"] {
        assert_eq!(project(&records, reader, &departed).unwrap(), ["m1"]);
    }
    assert_eq!(project(&records, "cy", &departed).unwrap(), ["m2"]);
    assert_eq!(
        project(&records, "nobody", &groups).unwrap(),
        Vec::<String>::new()
    );
    assert_eq!((records, groups), original);
}

#[test]
fn per_character_and_writer_as_witness() {
    let records = snapshot();
    let groups = [group("crew", Sharing::PerCharacter, &["ann", "bob", "cy"])];
    assert_eq!(project(&records, "ann", &groups).unwrap(), ["m1"]);
    assert_eq!(project(&records, "bob", &groups).unwrap(), ["m1"]);
    assert_eq!(project(&records, "cy", &groups).unwrap(), ["m2"]);
    assert_eq!(project(&records, "cy", &[]).unwrap(), ["m2"]);
    let writer_only = [record("writer", "ann", &[])];
    assert_eq!(
        project(
            &writer_only,
            "bob",
            &[group("g", Sharing::Shared, &["ann", "bob"])]
        )
        .unwrap(),
        ["writer"]
    );
}

#[test]
fn multiple_groups_union_only_current_direct_witnesses() {
    let records = [
        record("a", "ann", &[]),
        record("b", "bob", &[]),
        record("c", "cy", &[]),
    ];
    let groups = [
        group("ab", Sharing::Shared, &["ann", "bob"]),
        group("bc", Sharing::Shared, &["bob", "cy"]),
        group("ac", Sharing::PerCharacter, &["ann", "cy"]),
    ];
    assert_eq!(project(&records, "ann", &groups).unwrap(), ["a", "b"]);
    assert_eq!(project(&records, "bob", &groups).unwrap(), ["a", "b", "c"]);
    assert_eq!(project(&records, "cy", &groups).unwrap(), ["b", "c"]);
    // Cy seeing a through Bob's projected view would be forbidden transitivity.
    assert_eq!(records[0].witness_ids, Vec::<String>::new());
}

#[test]
fn unicode_raw_identity_order_and_permutation() {
    let composed = "é";
    let decomposed = "e\u{301}";
    let mut records = vec![
        record(composed, composed, &[]),
        record(decomposed, decomposed, &[]),
        record("a", composed, &[decomposed]),
        record("A", composed, &[]),
    ];
    let mut groups = vec![
        group(composed, Sharing::Shared, &[composed, decomposed]),
        group(decomposed, Sharing::PerCharacter, &[]),
    ];
    let expected = ["A", "a", decomposed, composed];
    assert_eq!(project(&records, composed, &groups).unwrap(), expected);
    records.reverse();
    groups.reverse();
    assert_eq!(project(&records, composed, &groups).unwrap(), expected);
    assert_eq!(
        project(&records, decomposed, &[]).unwrap(),
        ["a", decomposed]
    );
    assert!(project(&records, "É", &groups).unwrap().is_empty());
    assert_eq!(
        project(
            &[record("r", "x", &[composed, decomposed])],
            decomposed,
            &[]
        )
        .unwrap(),
        ["r"]
    );
}

#[test]
fn malformed_ids_refuse_in_every_position_even_when_excluded() {
    for invalid in [
        "".to_owned(),
        "\0".into(),
        "x\n".into(),
        "\u{7f}".into(),
        "\u{85}".into(),
        "é".repeat(64) + "a",
    ] {
        assert!(project(&[], &invalid, &[]).is_err());
        for r in [
            record(&invalid, "ann", &[]),
            record("r", &invalid, &[]),
            record("r", "ann", &[&invalid]),
        ] {
            assert!(project(&[r], "outsider", &[]).is_err());
        }
        for g in [
            group(&invalid, Sharing::PerCharacter, &[]),
            group("g", Sharing::PerCharacter, &[&invalid]),
        ] {
            assert!(project(&[], "outsider", &[g]).is_err());
        }
    }
    // Whitespace and format scalars are not controls: no trimming/normalization.
    for valid in [" ".to_owned(), "\u{200d}".into(), "é".repeat(64)] {
        assert_eq!(
            project(
                &[record(&valid, &valid, &[&valid])],
                &valid,
                &[group(&valid, Sharing::Shared, &[&valid])]
            )
            .unwrap(),
            [valid]
        );
    }
}

#[test]
fn duplicates_refuse_in_each_collection_even_when_unused() {
    let good = record("r", "ann", &[]);
    assert_eq!(
        project(&[good.clone(), good.clone()], "outsider", &[]),
        Err(Error::DuplicateId)
    );
    for witnesses in [&["bob", "bob"][..], &["ann", "ann"][..]] {
        assert_eq!(
            project(&[record("r", "ann", witnesses)], "outsider", &[]),
            Err(Error::DuplicateId)
        );
    }
    let g = group("g", Sharing::PerCharacter, &[]);
    assert_eq!(
        project(&[], "outsider", &[g.clone(), g]),
        Err(Error::DuplicateId)
    );
    assert_eq!(
        project(
            &[],
            "outsider",
            &[group("g", Sharing::PerCharacter, &["ann", "ann"])]
        ),
        Err(Error::DuplicateId)
    );
    // Reusing IDs across collections, including the explicit writer, is valid.
    assert_eq!(
        project(
            &[record("ann", "ann", &["ann"])],
            "ann",
            &[group("ann", Sharing::Shared, &["ann"])]
        )
        .unwrap(),
        ["ann"]
    );
}

#[test]
fn inclusive_collection_bounds_and_implicit_writer() {
    let names: Vec<_> = (0..MAX_WITNESSES).map(|n| format!("w{n}")).collect();
    let refs: Vec<_> = names.iter().map(String::as_str).collect();
    let r = record("r", "w0", &refs);
    assert_eq!(
        project(std::slice::from_ref(&r), "w63", &[]).unwrap(),
        ["r"]
    );
    assert_eq!(
        project(&[record("r", "extra", &refs[..63])], "extra", &[]).unwrap(),
        ["r"]
    );
    assert_eq!(
        project(&[record("r", "extra", &refs)], "outsider", &[]),
        Err(Error::Limit("witnesses"))
    );
    let mut over = r.clone();
    over.witness_ids.push("extra".into());
    assert_eq!(
        project(&[over], "outsider", &[]),
        Err(Error::Limit("witnesses"))
    );
    let g = group("g", Sharing::Shared, &refs);
    assert_eq!(
        project(&[r], "w1", std::slice::from_ref(&g)).unwrap(),
        ["r"]
    );
    let mut over = g;
    over.member_ids.push("extra".into());
    over.sharing = Sharing::PerCharacter;
    assert_eq!(
        project(&[], "outsider", &[over]),
        Err(Error::Limit("members"))
    );
    let mut groups: Vec<_> = (0..MAX_GROUPS)
        .map(|n| group(&format!("g{n}"), Sharing::PerCharacter, &[]))
        .collect();
    assert_eq!(project(&[], "ann", &groups).unwrap(), Vec::<String>::new());
    groups.push(group("extra", Sharing::PerCharacter, &[]));
    assert_eq!(project(&[], "ann", &groups), Err(Error::Limit("groups")));
    let mut records: Vec<_> = (0..MAX_RECORDS)
        .map(|n| record(&format!("r{n}"), "ann", &[]))
        .collect();
    assert_eq!(project(&records, "ann", &[]).unwrap().len(), MAX_RECORDS);
    records.push(record("extra", "ann", &[]));
    assert_eq!(
        project(&records, "outsider", &[]),
        Err(Error::Limit("records"))
    );
    assert_eq!(
        project(&snapshot(), "ann", &[]).unwrap(),
        ["m1"],
        "refusal retains no state"
    );
}

#[allow(dead_code)]
#[path = "../examples/memory_view_projection.rs"]
mod departure_example;

#[test]
fn offline_projection_recall_rendering() {
    let (records, payloads) = departure_example::snapshots();
    let before = [group("crew", Sharing::Shared, &["ann", "bob", "cy"])];
    let after = [group("crew", Sharing::Shared, &["ann", "bob"])];
    let original = (
        records.clone(),
        payloads.clone(),
        before.clone(),
        after.clone(),
    );
    let replay = |reader, groups: &[MemoryViewGroup]| {
        departure_example::replay(&records, &payloads, reader, groups).unwrap()
    };
    assert_eq!(
        replay("ann", &before)[0],
        "You gave bob the lantern and said \"{ann} is kind\""
    );
    assert_eq!(
        replay("bob", &before)[0],
        "Annie gave you the lantern and said \"{ann} is kind\""
    );
    assert_eq!(replay("bob", &before), replay("bob", &before));
    assert_eq!(
        replay("cy", &after),
        ["lantern oil is stored in the cellar"]
    );
    assert_eq!(replay("ann", &after).len(), 1);
    assert_eq!((records, payloads, before, after), original);
}
