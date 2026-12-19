use coglet_runtime::task_scope::{TaskBudget, TaskScope, TaskScopeError as E, TaskScopeRouter};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

fn scopes() -> BTreeSet<String> {
    ["llm.complete", "adapter.act"].map(str::to_owned).into()
}
fn budget(calls: u64) -> TaskBudget {
    TaskBudget {
        max_calls: calls,
        max_tokens: 1000,
        deadline: Instant::now() + Duration::from_secs(60),
    }
}
fn child(parent: &TaskScope, name: &str) -> TaskScope {
    parent
        .child(
            name.into(),
            parent.envelope().scopes.clone(),
            parent.envelope().budget.clone(),
        )
        .unwrap()
}

#[test]
fn task_scope_tree_cap() {
    let mut router = TaskScopeRouter::new(100).unwrap();
    let (program, root) = router.root("root".into(), scopes(), budget(5), 1).unwrap();
    let mut leaves = vec![root.clone()];
    for depth in 0..3 {
        leaves = leaves
            .iter()
            .flat_map(|p| (0..3).map(move |n| child(p, &format!("{depth}/{n}"))))
            .collect();
    }
    for (i, leaf) in leaves.iter().enumerate() {
        let cap = if i % 2 == 0 {
            "llm.complete"
        } else {
            "adapter.act"
        };
        router.submit(program, leaf, cap.into(), 10, ()).unwrap();
    }
    let mut actual_outbound = 0;
    let mut refused = 0;
    while let Some(call) = router.dispatch_next(|_, _| {
        actual_outbound += 1;
    }) {
        match call.result {
            Ok(()) => {}
            Err(E::Calls) => refused += 1,
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(actual_outbound, 5);
    assert_eq!(refused, 22);
    assert_eq!(root.usage().unwrap().calls, 5);
    assert_eq!(root.usage().unwrap().tokens, 50);

    // Cancellation is tested with available budget so exhaustion cannot mask it.
    let (program, root) = router
        .root("cancel".into(), scopes(), budget(100), 1)
        .unwrap();
    let descendant = child(&child(&child(&root, "a"), "b"), "c");
    router
        .submit(program, &descendant, "adapter.act".into(), 1, ())
        .unwrap();
    root.cancel().unwrap();
    assert_eq!(descendant.check_active(), Err(E::Cancelled));
    assert_eq!(
        router
            .dispatch_next(|_, _| panic!("cancelled transport entered"))
            .unwrap()
            .result,
        Err(E::Cancelled)
    );
    assert_eq!(
        router.submit(program, &descendant, "llm.complete".into(), 1, ()),
        Err(E::Cancelled)
    );
    assert_eq!(root.usage().unwrap().calls, 0);
}

#[test]
fn task_scope_monotonic_envelope() {
    let mut router = TaskScopeRouter::<()>::new(20).unwrap();
    let b = budget(5);
    let (program, root) = router.root("root".into(), scopes(), b.clone(), 1).unwrap();
    let narrower: BTreeSet<String> = ["llm.complete".into()].into();
    let mut small = b.clone();
    small.max_calls = 2;
    small.max_tokens = 20;
    small.deadline -= Duration::from_secs(1);
    let c = root
        .child("child".into(), narrower.clone(), small.clone())
        .unwrap();
    assert_eq!(c.envelope().delegation_chain, ["root", "child"]);
    assert_eq!(root.envelope().budget, b);
    assert!(matches!(
        c.child("bad".into(), scopes(), small.clone()),
        Err(E::Widening)
    ));
    for widened in [
        TaskBudget {
            max_calls: 3,
            ..small.clone()
        },
        TaskBudget {
            max_tokens: 21,
            ..small.clone()
        },
        TaskBudget {
            deadline: b.deadline,
            ..small.clone()
        },
    ] {
        assert!(matches!(
            c.child("bad".into(), narrower.clone(), widened),
            Err(E::Widening)
        ));
    }
    let grandchild = child(&c, "grandchild");
    assert_eq!(
        router.submit(program, &grandchild, "adapter.act".into(), 0, ()),
        Err(E::Widening)
    );
    router
        .submit(program, &grandchild, "llm.complete".into(), 21, ())
        .unwrap();
    assert_eq!(
        router
            .dispatch_next(|_, _| panic!("token limit bypass"))
            .unwrap()
            .result,
        Err(E::Tokens)
    );
    assert_eq!(root.usage().unwrap().calls, 0); // refusal is atomic
    for scope in [&c, &grandchild, &c.clone()] {
        router
            .submit(program, scope, "llm.complete".into(), 10, ())
            .unwrap();
    }
    assert!(router.dispatch_next(|_, _| ()).unwrap().result.is_ok());
    assert!(router.dispatch_next(|_, _| ()).unwrap().result.is_ok());
    assert_eq!(
        router
            .dispatch_next(|_, _| panic!("child cap bypass"))
            .unwrap()
            .result,
        Err(E::Calls)
    );
    assert_eq!(root.usage().unwrap().calls, 2);
    assert_eq!(c.usage().unwrap().calls, 2);
    assert_eq!(grandchild.usage().unwrap().calls, 1);

    let (other, foreign) = router.root("other".into(), scopes(), b, 1).unwrap();
    assert_eq!(
        router.submit(program, &foreign, "llm.complete".into(), 0, ()),
        Err(E::UnknownProgram)
    );
    assert_eq!(
        router.submit(other, &root, "llm.complete".into(), 0, ()),
        Err(E::UnknownProgram)
    );
    let mut foreign_router = TaskScopeRouter::new(1).unwrap();
    let (same_id, _) = foreign_router
        .root("collision".into(), scopes(), budget(5), 1)
        .unwrap();
    assert_eq!(same_id, program);
    assert_eq!(
        foreign_router.submit(same_id, &root, "llm.complete".into(), 0, ()),
        Err(E::UnknownProgram)
    );
}

#[test]
fn weighted_vtc_and_late_join() {
    let mut router = TaskScopeRouter::new(400).unwrap();
    let (a, sa) = router.root("a".into(), scopes(), budget(1000), 2).unwrap();
    let (b, sb) = router.root("b".into(), scopes(), budget(1000), 1).unwrap();
    for _ in 0..100 {
        router.submit(a, &sa, "llm.complete".into(), 0, ()).unwrap();
        router.submit(b, &sb, "llm.complete".into(), 0, ()).unwrap();
    }
    for _ in 0..60 {
        router.dispatch_next(|_, _| ()).unwrap().result.unwrap();
    }
    assert_eq!(sa.usage().unwrap().calls, 40);
    assert_eq!(sb.usage().unwrap().calls, 20);
    let (c, sc) = router
        .root("late".into(), scopes(), budget(1000), 1)
        .unwrap();
    for _ in 0..20 {
        router.submit(c, &sc, "llm.complete".into(), 0, ()).unwrap();
    }
    let mut counts = [0i32; 3];
    for _ in 0..40 {
        let id = router.dispatch_next(|_, _| ()).unwrap().program as usize;
        counts[id] += 1;
    }
    assert_eq!(counts, [20, 10, 10]);
}

#[test]
fn deadline_cancel_and_queue_lifecycle() {
    let mut router = TaskScopeRouter::new(1).unwrap();
    let (id, root) = router.root("root".into(), scopes(), budget(10), 1).unwrap();
    let c = child(&root, "cancelled");
    let sibling = child(&root, "sibling");
    c.cancel().unwrap();
    assert_eq!(c.check_active(), Err(E::Cancelled));
    assert_eq!(sibling.check_active(), Ok(()));
    router
        .submit(id, &sibling, "adapter.act".into(), 0, ())
        .unwrap();
    assert_eq!(
        router.submit(id, &root, "adapter.act".into(), 0, ()),
        Err(E::QueueFull)
    );
    assert_eq!(router.remove(id), Err(E::QueueFull));
    router
        .dispatch_next(|_, task| task.check_active().unwrap())
        .unwrap()
        .result
        .unwrap();
    router.remove(id).unwrap();
    assert_eq!(root.check_active(), Err(E::Cancelled));
    assert_eq!(router.pending(), 0);
    let (expired, old) = router
        .root(
            "old".into(),
            scopes(),
            TaskBudget {
                deadline: Instant::now() - Duration::from_secs(1),
                ..budget(5)
            },
            1,
        )
        .unwrap();
    assert_eq!(
        router.submit(expired, &old, "llm.complete".into(), 0, ()),
        Err(E::Deadline)
    );
    assert!(matches!(
        old.child("no".into(), scopes(), old.envelope().budget.clone()),
        Err(E::Deadline)
    ));
}

#[test]
fn forwarding_requires_source_ancestry() {
    let mut router = TaskScopeRouter::<()>::new(10).unwrap();
    let (_, root) = router.root("root".into(), scopes(), budget(5), 1).unwrap();
    let source = child(&root, "source");
    let target = child(&source, "target");
    let sibling = child(&root, "sibling");
    assert!(target.is_attenuation_of(&source).unwrap());
    assert!(!root.is_attenuation_of(&source).unwrap());
    assert!(!sibling.is_attenuation_of(&source).unwrap());
    source.cancel().unwrap();
    assert_eq!(target.is_attenuation_of(&source), Err(E::Cancelled));
}

// ---------------------------------------------------------------------------
// #657 acceptance audit (docs/ideas/causal-staged-surfaces-and-root-taskscope.md).
//
// Already covered above, not repeated here:
//  * depth-3 3-ary tree, root max_calls=5: exactly 5 outbound, 22 refused, root
//    usage 5, queued-descendant cancel refused (`task_scope_tree_cap`).
//  * child scope/calls/tokens/deadline widening, submit-time scope refusal,
//    atomic refusal, foreign-program refusal (`task_scope_monotonic_envelope`).
//  * weighted per-root VTC and late join (`weighted_vtc_and_late_join`).
// The tests below close the remaining gaps: mid-flight and concurrent root
// cancellation, brand-new scope widening and deep re-widening, fail-closed
// invalid envelopes, and fan-out vs 1-wide sibling fairness.
// ---------------------------------------------------------------------------

/// Depth-3, 3-ary tree (27 leaves) below `root`.
fn depth3_leaves(root: &TaskScope) -> Vec<TaskScope> {
    let mut level = vec![root.clone()];
    for depth in 0..3 {
        level = level
            .iter()
            .flat_map(|p| (0..3).map(move |n| child(p, &format!("{depth}/{n}"))))
            .collect();
    }
    assert_eq!(level.len(), 27);
    level
}

#[test]
fn depth3_root_cancel_mid_flight_stops_tree_immediately() {
    let mut router = TaskScopeRouter::new(100).unwrap();
    let (program, root) = router.root("root".into(), scopes(), budget(5), 1).unwrap();
    let leaves = depth3_leaves(&root);
    for leaf in &leaves {
        router
            .submit(program, leaf, "llm.complete".into(), 1, ())
            .unwrap();
    }
    let mut outbound = 0;
    for _ in 0..3 {
        router
            .dispatch_next(|_, _| outbound += 1)
            .unwrap()
            .result
            .unwrap();
    }
    assert_eq!((outbound, root.usage().unwrap().calls), (3, 3));

    // Budget (2 calls) remains, so only cancellation can explain refusals.
    root.cancel().unwrap();
    for leaf in &leaves {
        assert_eq!(leaf.check_active(), Err(E::Cancelled));
    }
    let mut refused = 0;
    while let Some(call) = router.dispatch_next(|_, _| outbound += 1) {
        assert_eq!(call.result, Err(E::Cancelled));
        refused += 1;
    }
    assert_eq!((outbound, refused), (3, 24));
    assert_eq!(root.usage().unwrap().calls, 3);
    assert_eq!(root.usage().unwrap().tokens, 3);
    assert_eq!(router.pending(), 0);
    // Nothing can be admitted or delegated afterwards, from any depth.
    assert_eq!(
        leaves[26].admit_outbound("llm.complete", 0),
        Err(E::Cancelled)
    );
    assert!(matches!(
        leaves[0].child("late".into(), scopes(), leaves[0].envelope().budget.clone()),
        Err(E::Cancelled)
    ));
}

#[test]
fn depth3_subtree_cancel_does_not_free_or_block_sibling_budget() {
    let mut router = TaskScopeRouter::new(100).unwrap();
    let (program, root) = router.root("root".into(), scopes(), budget(5), 1).unwrap();
    let left = child(&root, "left");
    let right = child(&root, "right");
    let left_leaf = child(&child(&left, "l1"), "l2");
    let right_leaf = child(&child(&right, "r1"), "r2");
    left.cancel().unwrap();
    for _ in 0..10 {
        router
            .submit(program, &left_leaf, "adapter.act".into(), 1, ())
            .unwrap_err(); // cancelled subtree refuses at submit
        router
            .submit(program, &right_leaf, "adapter.act".into(), 1, ())
            .unwrap();
    }
    let (mut ok, mut calls) = (0, 0);
    while let Some(call) = router.dispatch_next(|_, _| ()) {
        match call.result {
            Ok(()) => ok += 1,
            Err(E::Calls) => calls += 1,
            other => panic!("unexpected {other:?}"),
        }
    }
    // The live sibling subtree still hits the root cap exactly; the cancelled
    // one neither consumed nor refunded any of it.
    assert_eq!((ok, calls), (5, 5));
    assert_eq!(root.usage().unwrap().calls, 5);
    assert_eq!(left.usage().unwrap().calls, 0);
    assert_eq!(left_leaf.check_active(), Err(E::Cancelled));
}

#[test]
fn depth3_tree_concurrent_admission_is_exactly_capped_and_cancel_is_linearized() {
    use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
    let mut router = TaskScopeRouter::<()>::new(1).unwrap();
    let (_, root) = router.root("root".into(), scopes(), budget(5), 1).unwrap();
    let leaves = depth3_leaves(&root);
    let admitted = AtomicU64::new(0);
    std::thread::scope(|s| {
        for leaf in &leaves {
            let admitted = &admitted;
            s.spawn(move || {
                for _ in 0..8 {
                    match leaf.admit_outbound("llm.complete", 1) {
                        Ok(()) => {
                            admitted.fetch_add(1, SeqCst);
                        }
                        Err(e) => assert_eq!(e, E::Calls),
                    }
                }
            });
        }
    });
    assert_eq!(admitted.load(SeqCst), 5);
    assert_eq!(root.usage().unwrap().calls, 5);
    assert_eq!(root.usage().unwrap().tokens, 5);

    // Cancel racing admissions on ample budget: every admission that returned Ok
    // is accounted, every later attempt (on any clone/depth) is Cancelled. The
    // budget is unbounded so only cancellation can end the workers.
    let (_, ample) = router
        .root("ample".into(), scopes(), budget(u64::MAX), 1)
        .unwrap();
    let leaves = depth3_leaves(&ample);
    let admitted = AtomicU64::new(0);
    std::thread::scope(|s| {
        for leaf in &leaves {
            let admitted = &admitted;
            s.spawn(move || {
                loop {
                    match leaf.admit_outbound("adapter.act", 0) {
                        Ok(()) => {
                            admitted.fetch_add(1, SeqCst);
                        }
                        Err(e) => {
                            assert_eq!(e, E::Cancelled);
                            break;
                        }
                    }
                }
            });
        }
        while admitted.load(SeqCst) == 0 {
            std::thread::yield_now();
        }
        ample.cancel().unwrap();
    });
    let final_calls = ample.usage().unwrap().calls;
    assert_eq!(final_calls, admitted.load(SeqCst));
    assert!(final_calls >= 1);
    for leaf in &leaves {
        assert_eq!(leaf.admit_outbound("adapter.act", 0), Err(E::Cancelled));
    }
    assert_eq!(ample.usage().unwrap().calls, final_calls);
}

#[test]
fn widening_is_rejected_fail_closed_at_every_depth_without_side_effects() {
    let mut router = TaskScopeRouter::<()>::new(10).unwrap();
    let b = budget(5);
    let (program, root) = router.root("root".into(), scopes(), b.clone(), 1).unwrap();

    // A capability the parent never held is widening even next to held ones,
    // and even when the parent holds the root's full set.
    for extra in ["net.exfil", "llm.complete.extra", "LLM.COMPLETE"] {
        let mut wider = scopes();
        wider.insert(extra.into());
        assert_eq!(
            root.child("bad".into(), wider.clone(), b.clone()).err(),
            Some(E::Widening)
        );
        let only: BTreeSet<String> = [extra.to_owned()].into();
        assert_eq!(
            root.child("bad".into(), only, b.clone()).err(),
            Some(E::Widening)
        );
    }
    // Refusals are fail-closed: no node, usage or chain change; a later honest
    // child is unaffected.
    assert_eq!(root.usage().unwrap(), Default::default());
    let ok = child(&root, "ok");
    assert_eq!(ok.envelope().delegation_chain, ["root", "ok"]);

    // Depth 3 chain narrowing calls 5 -> 4 -> 3 -> 2 and scopes down to one cap.
    let one: BTreeSet<String> = ["adapter.act".into()].into();
    let mut level_budget = b.clone();
    let mut node = root.clone();
    let mut chain = vec![];
    for (depth, calls) in [4u64, 3, 2].into_iter().enumerate() {
        level_budget.max_calls = calls;
        level_budget.max_tokens -= 100;
        let scopes = if depth == 2 { one.clone() } else { scopes() };
        node = node
            .child(format!("n{depth}"), scopes, level_budget.clone())
            .unwrap();
        chain.push(node.clone());
    }
    let leaf = chain[2].clone();
    // Re-widen to any ancestor's (or the root's) ceiling from the deepest node.
    for ancestor in std::iter::once(&root).chain(chain[..2].iter()) {
        let a = ancestor.envelope();
        assert_eq!(
            leaf.child("w".into(), one.clone(), a.budget.clone()).err(),
            Some(E::Widening),
            "calls/tokens widened to {}",
            a.identity
        );
        if a.scopes != one {
            assert_eq!(
                leaf.child("w".into(), a.scopes.clone(), leaf.envelope().budget.clone())
                    .err(),
                Some(E::Widening),
                "scopes widened to {}",
                a.identity
            );
        }
    }
    let mut late = leaf.envelope().budget.clone();
    late.deadline += Duration::from_millis(1);
    assert_eq!(
        leaf.child("w".into(), one.clone(), late).err(),
        Some(E::Widening)
    );
    // Equal-to-parent is allowed (attenuation is non-strict), and charges roll up.
    let same = leaf
        .child("same".into(), one.clone(), leaf.envelope().budget.clone())
        .unwrap();
    router
        .submit(program, &same, "adapter.act".into(), 1, ())
        .unwrap();
    // The deepest node's scope is narrower than the root's: its siblings' caps
    // are not reachable through it.
    assert_eq!(
        router.submit(program, &same, "llm.complete".into(), 1, ()),
        Err(E::Widening)
    );
    assert_eq!(router.pending(), 1);
    assert!(router.dispatch_next(|_, _| ()).unwrap().result.is_ok());
    assert_eq!(
        [&root, &chain[0], &chain[1], &chain[2], &same].map(|s| s.usage().unwrap().calls),
        [1; 5]
    );
}

#[test]
fn out_of_scope_capability_is_refused_without_charging_any_ancestor() {
    let mut router = TaskScopeRouter::<()>::new(10).unwrap();
    let (program, root) = router.root("root".into(), scopes(), budget(5), 1).unwrap();
    let narrow: BTreeSet<String> = ["llm.complete".into()].into();
    let c = root
        .child("c".into(), narrow, root.envelope().budget.clone())
        .unwrap();
    for cap in ["adapter.act", "unknown", ""] {
        assert_eq!(c.admit_outbound(cap, 0), Err(E::Widening));
        assert_eq!(
            router.submit(program, &c, cap.into(), 0, ()),
            Err(E::Widening)
        );
    }
    assert_eq!(router.pending(), 0);
    assert_eq!(root.usage().unwrap(), Default::default());
    assert_eq!(c.usage().unwrap(), Default::default());
    assert_eq!(root.virtual_service().unwrap().0, 0);
}

#[test]
fn invalid_envelopes_are_rejected_fail_closed() {
    let mut router = TaskScopeRouter::<()>::new(10).unwrap();
    assert_eq!(
        router.root("".into(), scopes(), budget(5), 1).err(),
        Some(E::InvalidEnvelope)
    );
    assert_eq!(
        router.root("r".into(), scopes(), budget(5), 0).err(),
        Some(E::InvalidEnvelope)
    );
    let blank: BTreeSet<String> = [String::new()].into();
    assert_eq!(
        router.root("r".into(), blank.clone(), budget(5), 1).err(),
        Some(E::InvalidEnvelope)
    );
    let (_, root) = router.root("r".into(), scopes(), budget(5), 1).unwrap();
    assert_eq!(
        root.child("".into(), scopes(), budget(5)).err(),
        Some(E::InvalidEnvelope)
    );
    assert_eq!(
        root.child("c".into(), blank, budget(5)).err(),
        Some(E::InvalidEnvelope)
    );
    assert_eq!(TaskScopeRouter::<()>::new(0).err(), Some(E::QueueFull));
}

/// Submit `calls` requests from each of `children` leaves under `root`
/// (10x fan-out when `children == 10`).
fn fan_out(
    router: &mut TaskScopeRouter<()>,
    program: u64,
    root: &TaskScope,
    children: usize,
    calls: usize,
) -> Vec<TaskScope> {
    let kids: Vec<_> = (0..children)
        .map(|n| child(root, &format!("kid{n}")))
        .collect();
    for _ in 0..calls {
        for kid in &kids {
            router
                .submit(program, kid, "llm.complete".into(), 1, ())
                .unwrap();
        }
    }
    kids
}

#[test]
fn ten_x_fan_out_tree_does_not_starve_one_wide_sibling_root() {
    let mut router = TaskScopeRouter::new(1000).unwrap();
    let (wide, wide_root) = router
        .root("wide".into(), scopes(), budget(1000), 1)
        .unwrap();
    let (narrow, narrow_root) = router
        .root("narrow".into(), scopes(), budget(1000), 1)
        .unwrap();
    // The fan-out tree is fully queued first: 10 children x 10 calls = 100,
    // against a 1-wide sibling with 10. FIFO would serve the sibling last.
    let kids = fan_out(&mut router, wide, &wide_root, 10, 10);
    for _ in 0..10 {
        router
            .submit(narrow, &narrow_root, "llm.complete".into(), 1, ())
            .unwrap();
    }
    let mut order = vec![];
    while let Some(call) = router.dispatch_next(|_, _| ()) {
        call.result.unwrap();
        order.push(call.program);
    }
    assert_eq!(order.len(), 110);
    // Per-root parity: equal weights alternate, so the sibling finishes within
    // its fair window (20 turns) instead of after 100 fan-out calls.
    let last_narrow = order.iter().rposition(|&p| p == narrow).unwrap();
    assert_eq!(last_narrow, 19);
    assert_eq!(order[..20].iter().filter(|&&p| p == wide).count(), 10);
    assert!(order[20..].iter().all(|&p| p == wide));
    // Every descendant call is charged back to the one root program.
    assert_eq!(wide_root.virtual_service().unwrap(), (100, 1));
    assert_eq!(narrow_root.virtual_service().unwrap(), (10, 1));
    assert_eq!(wide_root.usage().unwrap().calls, 100);
    assert_eq!(narrow_root.usage().unwrap().calls, 10);
    assert!(kids.iter().all(|k| k.usage().unwrap().calls == 10));
}

#[test]
fn capped_fan_out_refusals_consume_turns_and_never_delay_sibling() {
    let mut router = TaskScopeRouter::new(1000).unwrap();
    // The fan-out root can only afford 5 calls; 95 of its 100 are refused.
    let (wide, wide_root) = router.root("wide".into(), scopes(), budget(5), 1).unwrap();
    let (narrow, narrow_root) = router
        .root("narrow".into(), scopes(), budget(1000), 1)
        .unwrap();
    fan_out(&mut router, wide, &wide_root, 10, 10);
    for _ in 0..10 {
        router
            .submit(narrow, &narrow_root, "adapter.act".into(), 1, ())
            .unwrap();
    }
    let (mut wide_ok, mut wide_refused, mut narrow_ok) = (0, 0, 0);
    let mut narrow_done_at = 0;
    for turn in 0..110 {
        let call = router.dispatch_next(|_, _| ()).unwrap();
        match (call.program == narrow, call.result) {
            (true, Ok(())) => {
                narrow_ok += 1;
                narrow_done_at = turn;
            }
            (false, Ok(())) => wide_ok += 1,
            (false, Err(E::Calls)) => wide_refused += 1,
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(router.dispatch_next(|_, _| ()).is_none());
    assert_eq!((wide_ok, wide_refused, narrow_ok), (5, 95, 10));
    assert_eq!(narrow_done_at, 19);
    // Refused attempts are not service the tree gets for free: they cost turns
    // but not tree-level virtual service or usage.
    assert_eq!(wide_root.virtual_service().unwrap().0, 5);
    assert_eq!(wide_root.usage().unwrap().calls, 5);
    assert_eq!(narrow_root.usage().unwrap().calls, 10);
}

#[test]
fn fan_out_does_not_bank_entitlement_against_a_late_one_wide_root() {
    let mut router = TaskScopeRouter::new(1000).unwrap();
    let (wide, wide_root) = router
        .root("wide".into(), scopes(), budget(1000), 1)
        .unwrap();
    fan_out(&mut router, wide, &wide_root, 10, 10);
    for _ in 0..50 {
        router.dispatch_next(|_, _| ()).unwrap().result.unwrap();
    }
    // The sibling arrives after the tree has already been served 50 calls: it is
    // placed at the active floor, so it neither waits behind the 50 remaining
    // fan-out calls nor receives a 50-call catch-up burst.
    let (late, late_root) = router
        .root("late".into(), scopes(), budget(1000), 1)
        .unwrap();
    for _ in 0..30 {
        router
            .submit(late, &late_root, "llm.complete".into(), 1, ())
            .unwrap();
    }
    let order: Vec<u64> = (0..40)
        .map(|_| router.dispatch_next(|_, _| ()).unwrap().program)
        .collect();
    assert_eq!(order.iter().filter(|&&p| p == late).count(), 20);
    assert_eq!(order.iter().filter(|&&p| p == wide).count(), 20);
    assert!(order.windows(2).all(|w| w[0] != w[1]), "{order:?}");
}
