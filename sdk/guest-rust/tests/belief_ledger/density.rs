//! Contradiction-density vertex counting.

use crate::support::*;
use coglet_guest_rust::belief_ledger::*;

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
