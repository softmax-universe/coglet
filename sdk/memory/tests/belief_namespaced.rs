//! The guest's namespaced API is available without depending on the guest.
use coglet_memory::belief::{self, namespaced as ns};

fn claim(id: &str, value: &str) -> ns::Claim {
    ns::Claim {
        id: id.into(),
        namespace: "ns".into(),
        entity: "device".into(),
        entity_id: "7".into(),
        attribute: "location".into(),
        value: value.into(),
        source: format!("source:{id}"),
        timestamp: 1,
        supersedes: vec![],
        conflicts_with: vec![],
        cash_out: None,
    }
}
fn query() -> ns::Query {
    ns::Query {
        namespace: "ns".into(),
        entity: "device".into(),
        entity_id: Some("7".into()),
        attribute: "location".into(),
    }
}

#[test]
fn sdk_namespaced_replay_and_atomic_checks() {
    let mut ledger = ns::Ledger::new();
    let mut a = claim("a", "kitchen");
    a.cash_out = Some(ns::CashOut {
        entity: None,
        entity_id: None,
        attribute: None,
        check: ns::Check::Equals {
            value: "kitchen".into(),
        },
    });
    ledger.append(a).unwrap();
    let bytes = ledger.encode();
    assert_eq!(
        ledger.append(claim("b", "hall")),
        Err(ns::Reject::InvariantViolated {
            claim_id: "a".into()
        })
    );
    assert_eq!(ledger.encode(), bytes);
    let mut b = claim("b", "hall");
    b.supersedes.push("a".into());
    ledger.append(b).unwrap();
    assert_eq!(ns::Ledger::decode(&ledger.encode()).unwrap(), ledger);
    assert_eq!(ledger.claims().len(), 2);
    assert!(
        matches!(ledger.resolve(&query()), ns::Resolution::Current { claim } if claim.id == "b")
    );
}

#[test]
fn shared_graph_preserves_api_specific_density_and_source_selection() {
    let mut namespaced = ns::Ledger::new();
    let mut timed = belief::Ledger::new();
    for id in ["a", "b", "c", "d"] {
        namespaced.append(claim(id, id)).unwrap();
        timed
            .append(belief::Batch {
                observations: vec![belief::Observation {
                    id: id.into(),
                    entity: "device:7".into(),
                    predicate: "location".into(),
                    value: id.into(),
                    source: "sensor".into(),
                    observed_at: 1,
                    verified: None,
                }],
                ..Default::default()
            })
            .unwrap();
    }
    // The namespaced contract counts six unordered pairs, not four vertices.
    assert_eq!(namespaced.density("ns").unresolved_conflicts, 6);
    assert_eq!(namespaced.density("ns").per_100_milli, 150_000);
    assert_eq!(timed.contradiction_density(1).conflicting, 4);
    assert_eq!(timed.contradiction_density(1).per_100(), 100.0);
    assert_eq!(namespaced.density("other").active_claims, 0);
    assert_eq!(timed.contradiction_density(0).active, 0);

    let mut equal = ns::Ledger::new();
    equal.append(claim("a", "same")).unwrap();
    equal.append(claim("b", "same")).unwrap();
    assert!(
        matches!(equal.resolve(&query()), ns::Resolution::Current { claim } if claim.id == "b")
    );
}

#[test]
fn namespaced_explicit_cross_key_conflict_is_not_lost() {
    let mut ledger = ns::Ledger::new();
    ledger.append(claim("a", "same")).unwrap();
    let mut b = claim("b", "same");
    b.attribute = "other".into();
    b.conflicts_with.push("a".into());
    ledger.append(b).unwrap();
    assert!(matches!(
        ledger.resolve(&query()),
        ns::Resolution::Abstain {
            reason: ns::AbstainReason::UnresolvedConflict { total: 2, .. }
        }
    ));
    assert_eq!(ledger.density("ns").unresolved_conflicts, 1);
}
