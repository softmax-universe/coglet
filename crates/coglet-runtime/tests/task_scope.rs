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
fn program_vtc_fairness() {
    let mut router = TaskScopeRouter::new(300).unwrap();
    let (wide_id, wide) = router
        .root("wide".into(), scopes(), budget(1000), 1)
        .unwrap();
    let (one_id, one) = router
        .root("one".into(), scopes(), budget(1000), 1)
        .unwrap();
    let children: Vec<_> = (0..10).map(|i| child(&wide, &i.to_string())).collect();
    // Ten-wide fanout contributes ten times as much queued work, not entitlement.
    for _ in 0..20 {
        for c in &children {
            router
                .submit(wide_id, c, "llm.complete".into(), 1, ())
                .unwrap();
        }
        router
            .submit(one_id, &one, "llm.complete".into(), 1, ())
            .unwrap();
    }
    let mut counts = [0i32; 2];
    for _ in 0..40 {
        let dispatch = router.dispatch_next(|_, _| ()).unwrap();
        dispatch.result.unwrap();
        counts[usize::from(dispatch.program == one_id)] += 1;
        assert!((counts[0] - counts[1]).abs() <= 1, "{counts:?}");
    }
    assert_eq!(counts, [20, 20]);
    assert_eq!(wide.usage().unwrap().calls, 20);
    assert_eq!(one.usage().unwrap().calls, 20);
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
