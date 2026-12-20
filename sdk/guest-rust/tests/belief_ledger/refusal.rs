//! Atomic refusal of invalid graph mutations and input immutability.

use crate::support::*;
use coglet_guest_rust::belief_ledger::*;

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
