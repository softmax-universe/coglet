#![cfg(not(target_arch = "wasm32"))]
use coglet_memory::{
    context::{Audience, HOUR_MS},
    sleep::*,
};
use coglet_memory_guest::sleep::SleepRunner;
use std::time::{Duration, Instant};

fn dep(owner: &str) -> Dependency {
    Dependency::new("trace", 1, owner, "local").unwrap()
}
fn snapshot(step: u64) -> Cut {
    Cut::new(
        step,
        vec![dep("memory")],
        vec![Entry::new("pinned memory", vec![dep("memory")]).unwrap()],
    )
    .unwrap()
}
#[test]
fn committed_step_loop_consolidates_off_thread_and_prunes_context_without_untainting() {
    let mut runner = SleepRunner::restore(0, vec![dep("memory")]).unwrap();
    runner
        .add_context(0, "ephemeral", vec![dep("conversation")])
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut committed = Vec::new();
    for step in 1..=200 {
        runner
            .step(snapshot(step), 0, true, vec![], |out| {
                committed.push(out.clone());
                Ok::<_, ()>(())
            })
            .unwrap()
            .unwrap();
    }
    while committed.is_empty() {
        assert!(Instant::now() < deadline);
        runner
            .step(snapshot(201), 3 * HOUR_MS, false, vec![], |out| {
                committed.push(out.clone());
                Ok::<_, ()>(())
            })
            .unwrap()
            .unwrap();
        std::thread::yield_now();
    }
    assert_eq!(runner.last_step(), 200);
    let output = &committed[0];
    assert_eq!(output.kept()[0].text(), "pinned memory");
    assert_eq!(output.account().dependencies().len(), 2);
    let context = runner.context(3 * HOUR_MS, Audience::Factory).unwrap();
    assert!(context.lines().is_empty());
    assert_eq!(context.dependencies().len(), 2, "expiry never declassifies");
    // A new logical step is below hard spacing, even with a suggestion.
    runner
        .step(
            snapshot(399),
            3 * HOUR_MS,
            true,
            vec![],
            |_| Ok::<_, ()>(()),
        )
        .unwrap()
        .unwrap();
    assert_eq!(runner.last_step(), 200);
}

#[test]
fn publication_refusal_retains_exact_cut_and_checkpoint() {
    let mut runner = SleepRunner::restore(0, vec![dep("memory")]).unwrap();
    runner
        .step(snapshot(200), 0, true, vec![], |_| Ok::<_, &str>(()))
        .unwrap()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let result = runner.step(snapshot(400), 0, true, vec![], |_| Err("revoked"));
        if result == Err("revoked") {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(runner.last_step(), 0);
    let mut published = false;
    runner
        .step(snapshot(201), 0, false, vec![], |out| {
            assert_eq!(serde_json::to_value(out.account()).unwrap()["step"], 200);
            published = true;
            Ok::<_, &str>(())
        })
        .unwrap()
        .unwrap();
    assert!(published);
    assert_eq!(runner.last_step(), 200);
}
