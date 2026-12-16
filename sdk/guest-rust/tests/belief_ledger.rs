use coglet_guest_rust::belief_ledger::*;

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
fn conflicting_writes_preserved() {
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
fn cash_out_refusal_is_atomic() {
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
fn density_counts_vertices_once() {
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
fn exact_and_over_bounds() {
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
fn strict_snapshot_replay() {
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
#[test]
fn retirement_time() {
    let mut l = Ledger::new();
    l.append(add(
        vec![
            claim("a", "x", 10),
            claim("b", "y", 20),
            claim("c", "z", 30),
        ],
        vec![],
    ))
    .unwrap();
    l.append(add(
        vec![],
        vec![
            edge("b", "a", Relation::Supersedes, 40),
            edge("c", "b", Relation::Refutes, 50),
        ],
    ))
    .unwrap();
    for (at, ids) in [
        (9, vec![]),
        (10, vec!["a"]),
        (20, vec!["a", "b"]),
        (39, vec!["a", "b", "c"]),
        (40, vec!["b", "c"]),
        (50, vec!["c"]),
        (u64::MAX, vec!["c"]),
    ] {
        let active = match l.resolve(Some("device:7"), "location", at) {
            Resolution::Belief(v) => v.iter().map(|c| c.id.as_str()).collect(),
            Resolution::Abstain(Abstain::Conflict(v)) => {
                assert_eq!(v, ids);
                continue;
            }
            Resolution::Abstain(Abstain::NoEvidence) => vec![],
            _ => panic!("unexpected identity refusal"),
        };
        assert_eq!(active, ids);
    }
    // Backdated append changes declared history, not an append-time cutoff.
    l.append(add(vec![], vec![edge("c", "a", Relation::Refutes, 30)]))
        .unwrap();
    assert_eq!(l.contradiction_density(30).active, 2);
}

#[test]
fn unchanged_inputs() {
    let b = add(vec![claim("a", "x", 0)], vec![]);
    let original = b.clone();
    let mut l = Ledger::new();
    l.append(b.clone()).unwrap();
    assert_eq!(b, original);
    let mut copy = l.clone();
    copy.append(add(vec![claim("b", "y", 0)], vec![])).unwrap();
    assert_eq!(l.observations(), original.observations);
    unchanged(&mut l, b.clone(), Error::Duplicate);
    assert_eq!(b, original);
}

#[test]
fn strict_fields_and_unicode() {
    let mut l = Ledger::new();
    l.append(add(vec![claim("a", "x", u64::MAX)], vec![]))
        .unwrap();
    let bytes = l.snapshot().unwrap();
    let text = String::from_utf8(bytes.clone()).unwrap();
    for bad in [
        text.replace(",\"verified\":null", ""),
        text.replace("\"verified\":null", "\"verified\":null,\"verified\":null"),
        text.replace("\"id\":\"a\"", "\"id\":\"a\",\"id\":\"b\""),
        text.replace("\"value\":\"x\"", "\"value\":\"\\ud800\""),
        text.replace("\"edges\":[]", "\"edges\":null"),
        text.replace("\"cash_out\":[]", "\"cash_out\":[],\"extra\":0"),
        text.replace("18446744073709551615", "18446744073709551616"),
    ] {
        assert_eq!(
            Ledger::reload(bad.as_bytes()),
            Err(Error::Snapshot),
            "{bad}"
        );
    }
    let mut malformed = bytes.clone();
    let pos = malformed.iter().position(|b| *b == b'x').unwrap();
    malformed[pos] = 0xff;
    assert_eq!(Ledger::reload(&malformed), Err(Error::Snapshot));
    assert_eq!(
        Ledger::reload(format!(" \n{text}\t").as_bytes()).unwrap(),
        l
    );
}

#[test]
fn future_retirement_cash_out_and_new_claim_exception() {
    let mut l = Ledger::new();
    let mut b = add(vec![verified("a")], vec![]);
    b.cash_out = vec![result("a", "true")];
    l.append(b).unwrap();
    let mut b = add(
        vec![claim("b", "hall", 2)],
        vec![edge("b", "a", Relation::Refutes, 100)],
    );
    b.cash_out = vec![result("a", "false")]; // Optional retired evidence need not pass.
    l.append(b).unwrap();
    assert!(matches!(
        l.resolve(Some("device:7"), "location", 2),
        Resolution::Abstain(Abstain::Conflict(_))
    ));
    l.append(add(vec![claim("c", "hall", 3)], vec![])).unwrap();
    let mut b = add(
        vec![verified("d")],
        vec![edge("b", "d", Relation::Supersedes, 100)],
    );
    b.cash_out = vec![result("d", "false")];
    unchanged(&mut l, b, Error::CashOutFailed("d".into()));
    assert_eq!(Ledger::reload(&l.snapshot().unwrap()).unwrap(), l);
}
#[test]
fn exact_snapshot_and_result_history_bounds() {
    let mut l = Ledger::new();
    // Construct a valid snapshot exactly at the inclusive serialized-byte limit.
    let mut observations: Vec<_> = (0..MAX_RECORDS)
        .map(|i| claim(&format!("r{i}"), "x", 0))
        .collect();
    l.append(add(observations.clone(), vec![])).unwrap();
    let mut remaining = MAX_SNAPSHOT_BYTES - l.snapshot().unwrap().len();
    for c in &mut observations {
        let extra = remaining.min(MAX_PAYLOAD_BYTES - 1);
        c.value.push_str(&"x".repeat(extra));
        remaining -= extra;
    }
    assert_eq!(remaining, 0);
    let mut exact = Ledger::new();
    exact.append(add(observations.clone(), vec![])).unwrap();
    assert_eq!(exact.snapshot().unwrap().len(), MAX_SNAPSHOT_BYTES);
    assert_eq!(Ledger::reload(&exact.snapshot().unwrap()).unwrap(), exact);
    let c = observations
        .iter_mut()
        .find(|c| c.value.len() < MAX_PAYLOAD_BYTES)
        .unwrap();
    c.value.push('x');
    unchanged(&mut Ledger::new(), add(observations, vec![]), Error::Limit);

    let mut l = Ledger::new();
    let mut initial = add(
        (0..16).map(|i| verified(&format!("v{i}"))).collect(),
        vec![],
    );
    initial.cash_out = (0..16).map(|i| result(&format!("v{i}"), "true")).collect();
    l.append(initial).unwrap();
    // 255 legal unique edge mutations plus the initial batch retain 4096 results.
    let edges: Vec<_> = (0..16)
        .flat_map(|i| {
            (i + 1..16).flat_map(move |j| {
                [Relation::Conflicts, Relation::Supersedes, Relation::Refutes]
                    .into_iter()
                    .map(move |r| edge(&format!("v{i}"), &format!("v{j}"), r, 1))
            })
        })
        .collect();
    for e in &edges[..255] {
        let mut b = add(vec![], vec![e.clone()]);
        b.cash_out = (0..16).map(|i| result(&format!("v{i}"), "true")).collect();
        l.append(b).unwrap();
    }
    let mut b = add(vec![], vec![edges[255].clone()]);
    b.cash_out = vec![result("v0", "true")];
    unchanged(&mut l, b, Error::Limit);
    assert_eq!(Ledger::reload(&l.snapshot().unwrap()).unwrap(), l);
}

#[test]
fn exact_utf8_identity_and_verification_bounds() {
    for field in 0..7 {
        let mut c = verified("v");
        let exact = "é".repeat(MAX_ID_BYTES / 2);
        match field {
            0 => c.id = exact,
            1 => c.entity = exact,
            2 => c.predicate = exact,
            3 => c.source = exact,
            4 => c.verified.as_mut().unwrap().check = exact,
            5 => c.value = "é".repeat(MAX_PAYLOAD_BYTES / 2),
            _ => c.verified.as_mut().unwrap().expected = "é".repeat(MAX_RESULT_BYTES / 2),
        }
        let v = c.verified.as_ref().unwrap();
        let mut b = add(vec![c.clone()], vec![]);
        b.cash_out = vec![CashOut {
            claim: c.id.clone(),
            check: v.check.clone(),
            result: v.expected.clone(),
        }];
        Ledger::new().append(b).unwrap();
        match field {
            0 => c.id.push('x'),
            1 => c.entity.push('x'),
            2 => c.predicate.push('x'),
            3 => c.source.push('x'),
            4 => c.verified.as_mut().unwrap().check.push('x'),
            5 => c.value.push('x'),
            _ => c.verified.as_mut().unwrap().expected.push('x'),
        }
        assert!(Ledger::new().append(add(vec![c], vec![])).is_err());
    }
    let mut l = Ledger::new();
    let mut c = claim("A", "same", 0);
    c.entity = "é".into();
    let mut d = c.clone();
    d.id = "a".into();
    d.entity = "e\u{301}".into();
    l.append(add(vec![c, d], vec![])).unwrap();
    for entity in ["é", "e\u{301}"] {
        assert!(
            matches!(l.resolve(Some(entity), "location", 0), Resolution::Belief(v) if v.len() == 1)
        );
    }
}
#[test]
fn positional_structs_are_not_snapshot_objects() {
    for bad in [
        r#"[1,[]]"#,
        r#"{"version":1,"batches":[[[],[],[]]]}"#,
        r#"{"version":1,"batches":[{"observations":[["a","e","p","v","s",0,null]],"edges":[],"cash_out":[]}]}"#,
    ] {
        assert_eq!(Ledger::reload(bad.as_bytes()), Err(Error::Snapshot));
    }
}
