//! Exact and over-limit byte, record, edge and snapshot bounds.

use crate::support::*;
use coglet_guest_rust::belief_ledger::*;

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
