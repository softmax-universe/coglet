//! Shared fixture builders for the belief-ledger test modules.

use coglet_guest_rust::belief_ledger::*;

pub fn claim(id: &str, value: &str, at: u64) -> Observation {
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
pub fn add(observations: Vec<Observation>, edges: Vec<Edge>) -> Batch {
    Batch {
        observations,
        edges,
        cash_out: vec![],
    }
}
pub fn edge(from: &str, to: &str, relation: Relation, effective_at: u64) -> Edge {
    Edge {
        from: from.into(),
        to: to.into(),
        relation,
        effective_at,
    }
}
pub fn verified(id: &str) -> Observation {
    let mut c = claim(id, "kitchen", 1);
    c.verified = Some(Verification {
        check: "location-v1".into(),
        expected: "true".into(),
    });
    c
}
pub fn result(id: &str, value: &str) -> CashOut {
    CashOut {
        claim: id.into(),
        check: "location-v1".into(),
        result: value.into(),
    }
}
pub fn unchanged(ledger: &mut Ledger, batch: Batch, error: Error) {
    let before = ledger.clone();
    let bytes = ledger.snapshot().unwrap();
    assert_eq!(ledger.append(batch), Err(error));
    assert_eq!(*ledger, before);
    assert_eq!(ledger.snapshot().unwrap(), bytes);
}
