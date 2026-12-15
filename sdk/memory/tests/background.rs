#![cfg(not(target_arch = "wasm32"))]
use coglet_memory::{background::*, sleep::*};
use std::time::{Duration, Instant};

fn dep(owner: &str) -> Dependency {
    Dependency::new("source", 1, owner, "private").unwrap()
}
fn cut(step: u64, owner: &str, text: &str) -> Cut {
    Cut::new(
        step,
        vec![dep(owner)],
        vec![Entry::new(text, vec![dep(owner)]).unwrap()],
    )
    .unwrap()
}
fn poll<E>(
    runner: &mut BackgroundSleep,
    mut publish: impl FnMut(&Output) -> Result<(), E>,
) -> Result<Result<bool, RunnerError>, E> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let result = runner.finish(&mut publish)?;
        if result != Ok(false) {
            return Ok(result);
        }
        assert!(Instant::now() < deadline, "worker failed to complete");
        std::thread::yield_now();
    }
}

#[test]
fn live_worker_is_single_flight_and_commits_only_after_publication() {
    let mut worker = BackgroundSleep::new(Sleep::new(0)).unwrap();
    assert_eq!(
        worker.submit(cut(199, "a", "early"), true, vec![]),
        Err(RunnerError::Sleep(Error::NotDue))
    );
    worker
        .submit(cut(200, "a", "snapshot"), true, vec![])
        .unwrap();
    assert_eq!(
        worker.submit(cut(400, "b", "later"), true, vec![]),
        Err(RunnerError::Busy)
    );
    // Publication models a fresh authorization/transaction refusal.
    assert_eq!(poll(&mut worker, |_| Err("revoked")), Err("revoked"));
    assert_eq!(worker.last_step(), 0);
    assert_eq!(
        worker.submit(cut(400, "b", "later"), true, vec![]),
        Err(RunnerError::Busy)
    );
    assert_eq!(
        poll(&mut worker, |out| {
            assert_eq!(out.kept()[0].text(), "snapshot");
            assert_eq!(out.account().dependencies(), &[dep("a")]);
            Ok::<_, &str>(())
        }),
        Ok(Ok(true))
    );
    assert_eq!(worker.last_step(), 200);
}

#[test]
fn background_budgets_and_taint_survive_restart_and_empty_cuts() {
    let historical = vec![dep("a"), dep("b")];
    let mut worker = BackgroundSleep::new(Sleep::restore(0, historical.clone()).unwrap()).unwrap();
    let entries = (0..64)
        .map(|i| Entry::new(format!("{i}{}", "界".repeat(20_000)), vec![dep("a")]).unwrap())
        .collect();
    let snapshot = Cut::new(200, historical.clone(), entries).unwrap();
    let asks = vec![Ask::new(AskKind::ReviewMemory, "local", "review").unwrap(); 3];
    assert_eq!(
        worker.submit(snapshot.clone(), true, vec![asks[0].clone(); 4]),
        Err(RunnerError::Sleep(Error::Limit("asks")))
    );
    worker.submit(snapshot, true, asks).unwrap();
    let mut baseline = None;
    poll(&mut worker, |out| {
        let bytes = serde_json::to_vec(out.kept()).unwrap().len();
        assert!(bytes <= MAX_KEPT_BYTES && bytes > MAX_KEPT_BYTES / 2);
        assert!(
            serde_json::to_string(out.account())
                .unwrap()
                .chars()
                .count()
                <= MAX_ACCOUNT_CHARS
        );
        assert_eq!(out.account().asks().len(), MAX_ASKS);
        assert!(
            out.kept()
                .iter()
                .all(|entry| entry.dependencies() == historical)
        );
        assert!(
            out.account()
                .asks()
                .iter()
                .all(|ask| ask.dependencies() == historical)
        );
        baseline = Some(out.account().dependencies().to_vec());
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
    drop(worker);
    let mut restored =
        BackgroundSleep::new(Sleep::restore(200, baseline.unwrap()).unwrap()).unwrap();
    restored
        .submit(Cut::new(400, vec![], vec![]).unwrap(), true, vec![])
        .unwrap();
    poll(&mut restored, |out| {
        assert!(out.kept().is_empty());
        assert_eq!(out.account().dependencies(), historical);
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
    // Different targets never inherit each other's owner labels or text.
    let mut other = BackgroundSleep::new(Sleep::new(0)).unwrap();
    other
        .submit(cut(200, "c", "isolated"), true, vec![])
        .unwrap();
    poll(&mut other, |out| {
        assert_eq!(out.kept()[0].text(), "isolated");
        assert_eq!(out.account().dependencies(), &[dep("c")]);
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn worker_failure_does_not_advance_and_drop_joins_outstanding_work() {
    let deps = (0..MAX_DEPENDENCIES)
        .map(|i| Dependency::new(format!("{i:0128}"), 1, "o".repeat(128), "s".repeat(128)).unwrap())
        .collect();
    let mut worker = BackgroundSleep::new(Sleep::new(0)).unwrap();
    worker
        .submit(Cut::new(200, deps, vec![]).unwrap(), true, vec![])
        .unwrap();
    let result = poll(&mut worker, |_| Ok::<_, ()>(())).unwrap();
    assert_eq!(
        result,
        Err(RunnerError::Sleep(Error::Limit("account chars")))
    );
    assert_eq!(worker.last_step(), 0);
    worker.submit(cut(200, "a", "retry"), true, vec![]).unwrap();
    drop(worker); // outstanding result cannot deadlock shutdown
}
