//! Conflict, supersession and logical-time retirement behavior.

use crate::support::*;
use coglet_guest_rust::belief_ledger::*;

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
