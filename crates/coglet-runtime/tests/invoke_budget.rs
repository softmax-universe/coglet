use coglet_runtime::invoke_budget::{InvokeBudget, InvokeError, InvokeJournal, InvokeRecord};

fn budget(depth: u32, tokens: u64, cost: u64) -> InvokeBudget {
    InvokeBudget {
        depth,
        tokens,
        cost,
    }
}

#[test]
fn invoke_budget_strictly_decreasing() {
    let mut journal = InvokeJournal::new(budget(4, 100, 100));
    {
        let mut first = journal
            .invoke("planner", b"plan".to_vec(), budget(3, 60, 50))
            .unwrap();
        {
            let mut second = first
                .invoke("worker", vec![1, 2], budget(2, 30, 20))
                .unwrap();
            let third = second.invoke("leaf", vec![], budget(1, 10, 5)).unwrap();
            assert_eq!(third.remaining(), budget(1, 10, 5));
        }
        assert_eq!(first.remaining(), budget(3, 30, 30));
        // Dropping descendants does not restore their reservations.
        first.invoke("sibling", vec![3], budget(2, 20, 20)).unwrap();
        assert_eq!(first.remaining(), budget(3, 10, 10));
    }
    assert_eq!(journal.remaining(), budget(4, 40, 50));
    let records = journal.records();
    assert_eq!(records.len(), 4);
    assert_eq!(
        records.iter().map(|r| r.parent).collect::<Vec<_>>(),
        vec![None, Some(0), Some(1), Some(0)]
    );
    for (id, r) in records.iter().enumerate() {
        assert_eq!(r.id, id);
        assert_eq!(r.outcome, Ok(()));
        assert!(r.requested.depth < r.inherited.depth);
        assert!(r.requested.tokens < r.inherited.tokens);
        assert!(r.requested.cost < r.inherited.cost);
    }
}

#[test]
fn invoke_widening_rejected() {
    // Equality is forbidden too; test each dimension independently.
    for requested in [
        budget(4, 9, 9),
        budget(5, 9, 9),
        budget(3, 100, 9),
        budget(3, 101, 9),
        budget(3, 9, 100),
        budget(3, 9, 101),
        budget(u32::MAX, u64::MAX, u64::MAX),
    ] {
        let mut journal = InvokeJournal::new(budget(4, 100, 100));
        assert!(matches!(
            journal.invoke("root", (), requested),
            Err(InvokeError::NotStrictlyDecreasing)
        ));
        assert_eq!(journal.remaining(), budget(4, 100, 100));
        assert_eq!(journal.records().len(), 1);
        assert_eq!(
            journal.records()[0].outcome,
            Err(InvokeError::NotStrictlyDecreasing)
        );
    }
    let mut journal = InvokeJournal::new(budget(5, 100, 100));
    {
        let mut child = journal.invoke("child", (), budget(4, 60, 60)).unwrap();
        child.invoke("leaf", (), budget(3, 40, 40)).unwrap();
        // Below original allowance but above remaining allowance: no sibling reuse.
        assert!(matches!(
            child.invoke("reuse", (), budget(3, 30, 30)),
            Err(InvokeError::NotStrictlyDecreasing)
        ));
        assert_eq!(child.remaining(), budget(4, 20, 20));
        // Below the root does not suffice: must be below the immediate parent.
        assert!(matches!(
            child.invoke("escape", (), budget(4, 10, 10)),
            Err(InvokeError::NotStrictlyDecreasing)
        ));
    }
    assert_eq!(journal.records().len(), 4);
}

#[test]
fn invoke_exhaustion_fail_closed() {
    for limit in [budget(0, 10, 10), budget(3, 0, 10), budget(3, 10, 0)] {
        let mut journal = InvokeJournal::new(limit);
        assert!(matches!(
            journal.invoke("blocked", (), budget(1, 1, 1)),
            Err(InvokeError::Exhausted)
        ));
        assert_eq!(journal.remaining(), limit);
        assert_eq!(journal.records()[0].outcome, Err(InvokeError::Exhausted));
    }
    for request in [budget(0, 1, 1), budget(1, 0, 1), budget(1, 1, 0)] {
        let mut journal = InvokeJournal::new(budget(3, 10, 10));
        assert!(matches!(
            journal.invoke("blocked", (), request),
            Err(InvokeError::Exhausted)
        ));
        assert_eq!(journal.remaining(), budget(3, 10, 10));
    }
    let mut journal = InvokeJournal::new(budget(3, 3, 3));
    {
        let mut child = journal.invoke("child", (), budget(2, 2, 2)).unwrap();
        let mut leaf = child.invoke("leaf", (), budget(1, 1, 1)).unwrap();
        assert!(matches!(
            leaf.invoke("too-deep", (), budget(0, 1, 1)),
            Err(InvokeError::Exhausted)
        ));
        assert!(leaf.invoke("same-depth", (), budget(1, 1, 1)).is_err());
    }
    // One remaining unit cannot fund a positive strictly smaller allocation.
    assert_eq!(journal.remaining(), budget(3, 1, 1));
    assert!(journal.invoke("empty", (), budget(1, 1, 1)).is_err());
    assert_eq!(journal.records().len(), 5);
    assert_eq!(journal.remaining(), budget(3, 1, 1));
}

#[test]
fn invoke_replay_identical() {
    fn replay() -> Vec<InvokeRecord<&'static str, Vec<u8>>> {
        let mut journal = InvokeJournal::new(budget(u32::MAX, u64::MAX, u64::MAX));
        {
            let mut child = journal
                .invoke("α", vec![0, 255], budget(3, 100, 100))
                .unwrap();
            child.invoke("leaf", vec![], budget(2, 50, 50)).unwrap();
            assert!(child.invoke("refused", vec![3], budget(2, 50, 50)).is_err());
            assert!(child.invoke("exhausted", vec![4], budget(0, 1, 1)).is_err());
        }
        journal.records().to_vec()
    }
    let first = replay();
    assert_eq!(first, replay());
    assert_eq!(first.len(), 4);
    assert_eq!(first[0].target, "α");
    assert_eq!(first[0].payload, vec![0, 255]);
    assert_eq!(first[0].parent, None);
    assert_eq!(first[1].parent, Some(0));
    assert_eq!(first[2].inherited, budget(3, 50, 50));
    assert_eq!(first[2].requested, budget(2, 50, 50));
    assert_eq!(first[2].outcome, Err(InvokeError::NotStrictlyDecreasing));
    assert_eq!(first[3].inherited, first[2].inherited);
    assert_eq!(first[3].outcome, Err(InvokeError::Exhausted));
}
