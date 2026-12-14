use coglet_memory::belief::*;

fn claim(id: &str, value: &str, at: u64) -> Observation {
    Observation {
        id: id.into(),
        entity: "device:7".into(),
        predicate: "location".into(),
        value: value.into(),
        source: format!("sensor:{id}"),
        observed_at: at,
        verified: None,
    }
}
fn add(observations: Vec<Observation>, edges: Vec<Edge>) -> Batch {
    Batch {
        observations,
        edges,
        cash_out: vec![],
    }
}
fn edge(from: &str, to: &str, relation: Relation, effective_at: u64) -> Edge {
    Edge {
        from: from.into(),
        to: to.into(),
        relation,
        effective_at,
    }
}
fn verified(id: &str) -> Observation {
    let mut c = claim(id, "kitchen", 1);
    c.verified = Some(Verification {
        check: "location-v1".into(),
        expected: "true".into(),
    });
    c
}
fn result(id: &str, value: &str) -> CashOut {
    CashOut {
        claim: id.into(),
        check: "location-v1".into(),
        result: value.into(),
    }
}
fn unchanged(ledger: &mut Ledger, batch: Batch, error: Error) {
    let before = ledger.clone();
    let bytes = ledger.snapshot().unwrap();
    assert_eq!(ledger.append(batch), Err(error));
    assert_eq!(*ledger, before);
    assert_eq!(ledger.snapshot().unwrap(), bytes);
}

#[test]
fn preserves_conflicting_timestamped_sources_and_resolves_only_explicitly() {
    let mut l = Ledger::new();
    l.append(add(
        vec![claim("a", "kitchen", 10), claim("b", "hall", 20)],
        vec![edge("a", "b", Relation::Conflicts, 20)],
    ))
    .unwrap();
    assert_eq!(l.observations().len(), 2);
    assert_eq!(l.observations()[0].source, "sensor:a");
    assert_eq!(l.observations()[1].observed_at, 20);
    assert_eq!(
        l.resolve(Some("device:7"), "location", 9),
        Resolution::Abstain(Abstain::NoEvidence)
    );
    assert!(
        matches!(l.resolve(Some("device:7"), "location", 10), Resolution::Belief(v) if v[0].id == "a")
    );
    assert_eq!(
        l.resolve(Some("device:7"), "location", 20),
        Resolution::Abstain(Abstain::Conflict(vec!["a".into(), "b".into()]))
    );
    l.append(add(vec![], vec![edge("b", "a", Relation::Supersedes, 30)]))
        .unwrap();
    assert!(
        matches!(l.resolve(Some("device:7"), "location", 30), Resolution::Belief(v) if v.len() == 1 && v[0].id == "b")
    );
    assert!(matches!(
        l.resolve(Some("device:7"), "location", 29),
        Resolution::Abstain(Abstain::Conflict(_))
    ));
    assert_eq!(l.observations().len(), 2);
    assert_eq!(l.edges().len(), 2);
}

#[test]
fn identity_collision_never_guessed_and_matching_sources_all_returned() {
    let mut l = Ledger::new();
    let mut other = claim("c", "hall", 1);
    other.entity = "device:8".into();
    l.append(add(
        vec![claim("b", "kitchen", 1), claim("a", "kitchen", 1), other],
        vec![],
    ))
    .unwrap();
    for identity in [None, Some("")] {
        assert_eq!(
            l.resolve(identity, "location", 100),
            Resolution::Abstain(Abstain::IdentityRequired)
        );
    }
    assert_eq!(
        l.resolve(Some("device"), "location", 100),
        Resolution::Abstain(Abstain::NoEvidence)
    );
    assert!(
        matches!(l.resolve(Some("device:7"), "location", 1), Resolution::Belief(v) if v.iter().map(|c| c.id.as_str()).collect::<Vec<_>>() == vec!["a", "b"])
    );
    l.append(add(vec![], vec![edge("a", "b", Relation::Conflicts, 2)]))
        .unwrap();
    assert!(matches!(
        l.resolve(Some("device:7"), "location", 2),
        Resolution::Abstain(Abstain::Conflict(_))
    ));
}

#[test]
fn atomic_cash_out_obligations_and_explicit_exceptions() {
    for relation in [Relation::Supersedes, Relation::Refutes] {
        let mut l = Ledger::new();
        unchanged(
            &mut l,
            add(vec![verified("a")], vec![]),
            Error::CashOutRequired("a".into()),
        );
        let mut initial = add(vec![verified("a")], vec![]);
        initial.cash_out.push(result("a", "true"));
        l.append(initial).unwrap();
        unchanged(
            &mut l,
            add(vec![claim("b", "hall", 2)], vec![]),
            Error::CashOutRequired("a".into()),
        );
        let mut failing = add(vec![claim("b", "hall", 2)], vec![]);
        failing.cash_out.push(result("a", "false"));
        unchanged(&mut l, failing, Error::CashOutFailed("a".into()));
        // A conflict annotation is not explicit retirement.
        let mut conflict = add(
            vec![claim("b", "hall", 2)],
            vec![edge("b", "a", Relation::Conflicts, 2)],
        );
        conflict.cash_out.push(result("a", "false"));
        unchanged(&mut l, conflict, Error::CashOutFailed("a".into()));
        // Both observations remain even when the obligation is explicitly retired.
        l.append(add(
            vec![claim("b", "hall", 2)],
            vec![edge("b", "a", relation, 2)],
        ))
        .unwrap();
        assert_eq!(l.observations()[0], verified("a"));
        assert!(
            matches!(l.resolve(Some("device:7"), "location", 2), Resolution::Belief(v) if v[0].id == "b")
        );
        l.append(add(vec![claim("c", "hall", 3)], vec![])).unwrap();
        assert_eq!(Ledger::reload(&l.snapshot().unwrap()).unwrap(), l);
    }
}

#[test]
fn results_cannot_be_duplicate_unknown_wrong_check_or_implied_verification() {
    let mut l = Ledger::new();
    let mut b = add(vec![verified("a")], vec![]);
    b.cash_out = vec![result("a", "true"), result("a", "true")];
    unchanged(&mut l, b.clone(), Error::Duplicate);
    b.cash_out = vec![result("missing", "true")];
    unchanged(&mut l, b.clone(), Error::Invalid("cash-out claim"));
    b.cash_out = vec![result("a", "true")];
    b.cash_out[0].check = "different".into();
    unchanged(&mut l, b, Error::Invalid("cash-out check"));
    let mut b = add(vec![claim("a", "kitchen", 1)], vec![]);
    b.cash_out = vec![result("a", "true")];
    unchanged(&mut l, b, Error::Invalid("cash-out check"));
    // New verified claims need a passing result even if immediately retired.
    unchanged(
        &mut l,
        add(
            vec![verified("a"), claim("b", "hall", 2)],
            vec![edge("b", "a", Relation::Refutes, 2)],
        ),
        Error::CashOutRequired("a".into()),
    );
    let mut b = add(vec![verified("a")], vec![]);
    b.cash_out.push(result("a", "true"));
    l.append(b).unwrap();
    let mut b = add(vec![claim("b", "hall", 2)], vec![]);
    b.cash_out.push(result("a", "true"));
    l.append(b).unwrap(); // Preserved verification, but a read still abstains on conflict.
    assert!(matches!(
        l.resolve(Some("device:7"), "location", 2),
        Resolution::Abstain(Abstain::Conflict(_))
    ));
}

#[test]
fn graph_duplicates_cycles_missing_and_scope_time_fail_atomically() {
    let mut l = Ledger::new();
    l.append(add(
        vec![claim("a", "x", 1), claim("b", "y", 2), claim("c", "z", 3)],
        vec![],
    ))
    .unwrap();
    unchanged(
        &mut l,
        add(vec![claim("a", "new", 4)], vec![]),
        Error::Duplicate,
    );
    unchanged(
        &mut l,
        add(vec![], vec![edge("a", "absent", Relation::Conflicts, 3)]),
        Error::MissingEndpoint,
    );
    unchanged(
        &mut l,
        add(vec![], vec![edge("a", "a", Relation::Refutes, 3)]),
        Error::Invalid("edge scope/time"),
    );
    unchanged(
        &mut l,
        add(vec![], vec![edge("b", "a", Relation::Supersedes, 1)]),
        Error::Invalid("edge scope/time"),
    );
    unchanged(
        &mut l,
        add(
            vec![],
            vec![
                edge("a", "b", Relation::Conflicts, 3),
                edge("b", "a", Relation::Conflicts, 4),
            ],
        ),
        Error::Duplicate,
    );
    unchanged(
        &mut l,
        add(
            vec![],
            vec![
                edge("a", "b", Relation::Supersedes, 3),
                edge("b", "c", Relation::Refutes, 3),
                edge("c", "a", Relation::Supersedes, 3),
            ],
        ),
        Error::Cycle,
    );
    let mut other = claim("d", "x", 1);
    other.entity = "device:8".into();
    unchanged(
        &mut l,
        add(vec![other], vec![edge("d", "a", Relation::Supersedes, 3)]),
        Error::Invalid("edge scope/time"),
    );
    let mut other = claim("d", "x", 1);
    other.predicate = "temperature".into();
    unchanged(
        &mut l,
        add(vec![other], vec![edge("d", "a", Relation::Refutes, 3)]),
        Error::Invalid("edge scope/time"),
    );
    l.append(add(vec![], vec![edge("b", "a", Relation::Supersedes, 3)]))
        .unwrap();
    unchanged(
        &mut l,
        add(vec![], vec![edge("b", "a", Relation::Supersedes, 4)]),
        Error::Duplicate,
    );
}

#[test]
fn density_denominator_counts_distinct_active_claims_not_edges() {
    let mut l = Ledger::new();
    assert_eq!(
        l.contradiction_density(0),
        Density {
            conflicting: 0,
            active: 0
        }
    );
    assert_eq!(l.contradiction_density(0).per_100(), 0.0);
    let mut other = claim("d", "other", 0);
    other.entity = "unrelated".into();
    l.append(add(
        vec![
            claim("a", "x", 1),
            claim("b", "y", 1),
            claim("c", "z", 1),
            other,
        ],
        vec![edge("a", "b", Relation::Conflicts, 1)],
    ))
    .unwrap();
    assert_eq!(
        l.contradiction_density(0),
        Density {
            conflicting: 0,
            active: 1
        }
    );
    assert_eq!(
        l.contradiction_density(1),
        Density {
            conflicting: 3,
            active: 4
        }
    );
    assert_eq!(l.contradiction_density(1).per_100(), 75.0);
    l.append(add(
        vec![],
        vec![
            edge("c", "a", Relation::Supersedes, 2),
            edge("c", "b", Relation::Refutes, 2),
        ],
    ))
    .unwrap();
    assert_eq!(
        l.contradiction_density(2),
        Density {
            conflicting: 0,
            active: 2
        }
    );
}

#[test]
fn bounds_records_payload_identifiers_and_result_history() {
    let mut l = Ledger::new();
    let mut c = claim("a", &"x".repeat(MAX_PAYLOAD_BYTES), 1);
    c.source = "s".repeat(MAX_ID_BYTES);
    l.append(add(vec![c.clone()], vec![])).unwrap();
    c.id = "b".into();
    c.value.push('x');
    unchanged(&mut l, add(vec![c], vec![]), Error::Invalid("observation"));
    let mut c = claim("b", "x", 1);
    c.entity = "e".repeat(MAX_ID_BYTES + 1);
    unchanged(&mut l, add(vec![c], vec![]), Error::Invalid("observation"));
    for field in 0..5 {
        let mut c = claim("b", "x", 1);
        match field {
            0 => c.id.clear(),
            1 => c.entity.clear(),
            2 => c.predicate.clear(),
            3 => c.source.clear(),
            _ => c.value.clear(),
        }
        unchanged(&mut l, add(vec![c], vec![]), Error::Invalid("observation"));
    }
    let records = (1..MAX_RECORDS)
        .map(|i| claim(&format!("r{i}"), "x", 1))
        .collect();
    l.append(add(records, vec![])).unwrap();
    unchanged(
        &mut l,
        add(vec![claim("overflow", "x", 1)], vec![]),
        Error::Limit,
    );
    unchanged(&mut l, Batch::default(), Error::Invalid("empty mutation"));
    let mut l = Ledger::new();
    let mut b = add(vec![verified("a")], vec![]);
    b.cash_out = vec![result("a", &"x".repeat(MAX_RESULT_BYTES + 1))];
    unchanged(&mut l, b, Error::Invalid("cash-out"));
    let mut b = add(vec![verified("a")], vec![]);
    b.cash_out = vec![result("a", "true"); MAX_RESULTS + 1];
    unchanged(&mut l, b, Error::Limit);
}

#[test]
fn edge_capacity_and_snapshot_capacity_are_atomic() {
    let mut l = Ledger::new();
    let records = (0..33).map(|i| claim(&format!("r{i}"), "x", 1)).collect();
    let edges: Vec<_> = (0..33)
        .flat_map(|i| {
            (i + 1..33)
                .map(move |j| edge(&format!("r{i}"), &format!("r{j}"), Relation::Conflicts, 1))
        })
        .collect();
    l.append(add(records, edges[..MAX_EDGES].to_vec())).unwrap();
    unchanged(
        &mut l,
        add(vec![], vec![edges[MAX_EDGES].clone()]),
        Error::Limit,
    );
    let mut l = Ledger::new();
    let records = (0..MAX_RECORDS)
        .map(|i| claim(&format!("r{i}"), &"x".repeat(MAX_PAYLOAD_BYTES), 1))
        .collect();
    unchanged(&mut l, add(records, vec![]), Error::Limit);
}

#[test]
fn snapshot_reload_replays_exactly_and_rejects_corruption() {
    let mut l = Ledger::new();
    l.append(add(vec![claim("a", "x", 1)], vec![])).unwrap();
    l.append(add(
        vec![claim("b", "y", 3)],
        vec![edge("b", "a", Relation::Supersedes, 4)],
    ))
    .unwrap();
    let bytes = l.snapshot().unwrap();
    let copy = Ledger::reload(&bytes).unwrap();
    assert_eq!(copy, l);
    assert_eq!(copy.snapshot().unwrap(), bytes);
    for at in [0, 1, 3, 4, u64::MAX] {
        assert_eq!(
            copy.resolve(Some("device:7"), "location", at),
            l.resolve(Some("device:7"), "location", at)
        );
        assert_eq!(copy.contradiction_density(at), l.contradiction_density(at));
    }
    assert_eq!(
        Ledger::reload(&vec![b' '; MAX_SNAPSHOT_BYTES + 1]),
        Err(Error::Limit)
    );
    for bad in [
        b"{}".as_slice(),
        b"{\"version\":2,\"batches\":[]}",
        b"{\"version\":1,\"batches\":[],\"extra\":1}",
        &bytes[..bytes.len() - 1],
    ] {
        assert_eq!(Ledger::reload(bad), Err(Error::Snapshot));
    }
    let mut corrupt: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    corrupt["batches"][1]["edges"][0]["to"] = "missing".into();
    assert_eq!(
        Ledger::reload(&serde_json::to_vec(&corrupt).unwrap()),
        Err(Error::MissingEndpoint)
    );
    // Reload must not trust supplied historical verification bytes.
    let mut b = add(vec![verified("v")], vec![]);
    b.cash_out.push(result("v", "true"));
    let mut l = Ledger::new();
    l.append(b).unwrap();
    let mut corrupt: serde_json::Value = serde_json::from_slice(&l.snapshot().unwrap()).unwrap();
    corrupt["batches"][0]["cash_out"][0]["result"] = "false".into();
    assert_eq!(
        Ledger::reload(&serde_json::to_vec(&corrupt).unwrap()),
        Err(Error::CashOutFailed("v".into()))
    );
}
