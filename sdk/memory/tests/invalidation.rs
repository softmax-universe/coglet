use coglet_memory::invalidation::{Edge, Error, Kind, Limits, analyze};

fn edge<'a>(from: &'a str, to: &'a str, kind: Kind) -> Edge<'a> {
    Edge { from, to, kind }
}

#[test]
fn three_note_supersedes_chain() {
    let nodes = ["one", "two", "three"];
    let edges = [
        edge("one", "two", Kind::Supersedes),
        edge("two", "three", Kind::Supersedes),
    ];
    let result = analyze(&nodes, &edges, &[], Limits::default()).unwrap();
    assert_eq!(
        result.heads,
        vec![
            ("one", Some("three")),
            ("three", Some("three")),
            ("two", Some("three"))
        ]
    );
    assert!(result.targets.is_empty());
    let result = analyze(&nodes, &edges, &["three"], Limits::default()).unwrap();
    assert!(result.heads.iter().all(|(_, head)| head.is_none()));
}

#[test]
fn exact_invalidation_excludes_invalid_targets() {
    let nodes = ["origin", "invalid", "summary", "unrelated", "later"];
    let edges = [
        edge("origin", "invalid", Kind::Provenance),
        edge("invalid", "summary", Kind::Reachability),
        edge("origin", "summary", Kind::Provenance),
        edge("summary", "later", Kind::Supersedes),
    ];
    let result = analyze(&nodes, &edges, &["origin", "invalid"], Limits::default()).unwrap();
    assert_eq!(
        result.targets,
        vec![
            ("invalid", "later"),
            ("invalid", "summary"),
            ("origin", "later"),
            ("origin", "summary")
        ]
    );
}

#[test]
fn cycle_and_bounds_refuse() {
    let nodes = ["a", "b", "c"];
    let edges = [
        edge("a", "b", Kind::Provenance),
        edge("b", "c", Kind::Reachability),
    ];
    let before = (nodes, edges, vec!["a"]);
    let base = Limits::default();
    // Exact measured work: 3 nodes + 1 invalidation + 2 edges + 3 topo
    // nodes + 2 topo edges + 3 reachable nodes + 2 reachable edges = 16.
    let exact = Limits {
        nodes: 3,
        edges: 2,
        depth: 2,
        work: 16,
        output: 5,
    };
    assert!(analyze(&nodes, &edges, &["a"], exact).is_ok());
    for (limits, error) in [
        (Limits { nodes: 2, ..base }, Error::Nodes),
        (Limits { edges: 1, ..base }, Error::Edges),
        (Limits { depth: 1, ..base }, Error::Depth),
        (Limits { work: 15, ..exact }, Error::Work),
        (Limits { output: 4, ..base }, Error::Output),
    ] {
        assert_eq!(analyze(&nodes, &edges, &["a"], limits), Err(error));
        assert_eq!((nodes, edges, vec!["a"]), before);
    }
    let cycle = [
        edge("a", "b", Kind::Supersedes),
        edge("b", "a", Kind::Provenance),
    ];
    assert_eq!(analyze(&nodes, &cycle, &[], base), Err(Error::Cycle));
    assert_eq!(
        analyze(&nodes, &[edge("c", "c", Kind::Reachability)], &[], base),
        Err(Error::Cycle)
    );
    assert!(
        analyze(
            &[],
            &[],
            &[],
            Limits {
                nodes: 0,
                edges: 0,
                depth: 0,
                work: 0,
                output: 0
            }
        )
        .is_ok()
    );
    let too_many = vec!["a"; coglet_memory::invalidation::MAX_NODES + 1];
    assert_eq!(
        analyze(
            &too_many,
            &[],
            &[],
            Limits {
                nodes: usize::MAX,
                ..base
            }
        ),
        Err(Error::Nodes)
    );
    let too_many = vec![edges[0]; coglet_memory::invalidation::MAX_EDGES + 1];
    assert_eq!(
        analyze(
            &nodes,
            &too_many,
            &[],
            Limits {
                edges: usize::MAX,
                ..base
            }
        ),
        Err(Error::Edges)
    );
}

#[test]
fn malformed_dangling_duplicate_and_ambiguous_refuse() {
    let nodes = ["a", "b", "c", "d"];
    let base = Limits::default();
    for (bad, error) in [("", Error::Malformed), ("missing", Error::Dangling)] {
        assert_eq!(
            analyze(&nodes, &[edge("a", bad, Kind::Provenance)], &[], base),
            Err(error)
        );
        assert_eq!(analyze(&nodes, &[], &[bad], base), Err(error));
    }
    assert_eq!(analyze(&[""], &[], &[], base), Err(Error::Malformed));
    assert_eq!(analyze(&["a", "a"], &[], &[], base), Err(Error::Duplicate));
    assert_eq!(
        analyze(&nodes, &[], &["a", "a"], base),
        Err(Error::Duplicate)
    );
    let e = edge("a", "b", Kind::Reachability);
    assert_eq!(analyze(&nodes, &[e, e], &[], base), Err(Error::Duplicate));
    let long = "x".repeat(129);
    assert_eq!(analyze(&[&long], &[], &[], base), Err(Error::Malformed));
    assert_eq!(
        analyze(&nodes, &[edge(&long, "a", Kind::Provenance)], &[], base),
        Err(Error::Malformed)
    );
    let fork = [
        edge("a", "b", Kind::Supersedes),
        edge("a", "c", Kind::Supersedes),
    ];
    assert_eq!(
        analyze(&nodes, &fork, &["b"], base),
        Err(Error::AmbiguousHead)
    );
    let diamond = [
        fork[0],
        fork[1],
        edge("b", "d", Kind::Supersedes),
        edge("c", "d", Kind::Supersedes),
    ];
    assert!(
        analyze(&nodes, &diamond, &[], base)
            .unwrap()
            .heads
            .iter()
            .all(|(_, head)| *head == Some("d"))
    );
}

#[test]
fn replay_is_identical() {
    let nodes = ["a", "b", "c", "d"];
    let edges = [
        edge("a", "b", Kind::Supersedes),
        edge("b", "c", Kind::Provenance),
        edge("a", "c", Kind::Reachability),
        edge("c", "d", Kind::Reachability),
    ];
    let expected = analyze(&nodes, &edges, &["a", "b"], Limits::default()).unwrap();
    for shift in 0..nodes.len() {
        let mut permuted = nodes;
        permuted.rotate_left(shift);
        let mut reversed = edges;
        reversed.reverse();
        assert_eq!(
            analyze(&permuted, &reversed, &["b", "a"], Limits::default()).unwrap(),
            expected
        );
    }
}

#[test]
fn plans_cannot_modify_receipts_or_revive_revocation() {
    use coglet_memory::quarantine::{
        Authority, Error as ReceiptError, Memory, Recall, Revocations,
    };
    let mut ledger = Revocations::default();
    let grant = ledger.grant("owner", "scope").unwrap();
    let mut memory = Memory::new(&mut ledger);
    memory
        .write("a", "old fact", &grant, Authority::Evidence, 1, None)
        .unwrap();
    memory
        .write("b", "new fact", &grant, Authority::Evidence, 2, Some("a"))
        .unwrap();
    let before = memory.checkpoint();
    let nodes = ["a", "b"];
    let edges = [edge("a", "b", Kind::Supersedes)];
    assert!(
        analyze(
            &nodes,
            &edges,
            &["a"],
            Limits {
                output: 0,
                ..Limits::default()
            }
        )
        .is_err()
    );
    let plan = analyze(&nodes, &edges, &[], Limits::default()).unwrap();
    assert_eq!(plan.heads[0], ("a", Some("b")));
    assert_eq!(memory.checkpoint(), before);
    let view = memory.recall("fact", Recall::Deep, 8).unwrap();
    assert_eq!(view.quarantine[0].id(), "a");
    assert_eq!(view.quarantine[0].superseded_at(), Some(2));
    memory.revoke("owner", "scope").unwrap();
    // Even an empty declared invalidation set cannot make a planned head readable.
    assert!(analyze(&nodes, &edges, &[], Limits::default()).is_ok());
    assert_eq!(memory.read("b"), Err(ReceiptError::Revoked));
    assert_eq!(memory.checkpoint(), before);
}
