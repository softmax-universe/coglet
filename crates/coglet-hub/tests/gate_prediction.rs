#![cfg(feature = "optimizer-operator")]
#[path = "gate_support/mod.rs"]
mod common;
use coglet_hub::gate::prediction::*;
use common::*;
#[test]
fn failed_live_prediction_automatically_recommends_rollback() {
    let result = score_live_try(&prediction(), &[step(20, 0), step(21, 0)]);
    let TryResult::Failed(recommendation) = result else {
        panic!("expected rollback")
    };
    assert_eq!(recommendation.policy_version, "policy-2");
    assert_eq!(recommendation.scorecard.rules[0].failed_steps, vec![21]);
    assert!(matches!(
        score_live_try(&prediction(), &[step(20, 0), step(21, 1)]),
        TryResult::Passed(_)
    ));
}
#[test]
fn live_tries_survive_restart_and_terminal_retries() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tries.sqlite");
    {
        let mut store = LiveTryStore::open(&path).unwrap();
        store.begin("try-1", prediction(), step(10, 0)).unwrap();
        assert!(store.begin("try-1", prediction(), step(10, 99)).is_err());
    }
    let saved;
    {
        let mut store = LiveTryStore::open(&path).unwrap();
        assert_eq!(
            store.load("try-1").unwrap().unwrap().trace(),
            &[step(10, 0)]
        );
        assert!(store.append("try-1", step(12, 0)).is_err());
        let mut changed_episode = step(11, 1);
        changed_episode.episode = "another-run/episode-1".into();
        assert!(store.append("try-1", changed_episode).is_err());
        saved = store.append("try-1", step(11, 0)).unwrap();
        assert!(matches!(saved.result(), TryResult::Failed(_)));
    }
    let mut store = LiveTryStore::open(&path).unwrap();
    assert_eq!(store.load("try-1").unwrap().unwrap(), saved);
    assert_eq!(store.append("try-1", step(11, 0)).unwrap(), saved);
    assert!(store.append("try-1", step(11, 3)).is_err());
    assert!(store.append("try-1", step(12, 3)).is_err());
}
#[test]
fn intermediate_progress_survives_restart_without_resetting_window() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("progress.sqlite");
    let mut p = prediction();
    p.within_steps = 3;
    p.expect[0].within_steps = 3;
    {
        let mut store = LiveTryStore::open(&path).unwrap();
        store.begin("progress", p.clone(), step(100, 0)).unwrap();
        let progress = store.append("progress", step(101, 5)).unwrap();
        assert!(matches!(progress.result(), TryResult::Inconclusive { .. }));
    }
    let mut store = LiveTryStore::open(&path).unwrap();
    let restored = store.load("progress").unwrap().unwrap();
    assert_eq!(restored.prediction(), &p);
    assert_eq!(restored.trace(), &[step(100, 0), step(101, 5)]);
    store.append("progress", step(102, 0)).unwrap();
    let final_try = store.append("progress", step(103, 0)).unwrap();
    assert!(matches!(final_try.result(), TryResult::Failed(_)));
    assert_eq!(final_try.trace()[0].step, 100);
}

#[test]
fn later_observations_cannot_change_a_terminal_comparison() {
    let p = prediction();
    let mut trace = vec![step(0, 0), step(1, 0)];
    let failed = score_live_try(&p, &trace);
    assert!(matches!(failed, TryResult::Failed(_)));
    let mut later = step(99, 100);
    later.policy_version = "replacement-policy".into();
    later.episode = "replacement-episode".into();
    trace.push(later);
    assert_eq!(score_live_try(&p, &trace), failed);
}

#[test]
fn validation_and_exact_per_mille_threshold() {
    let mut p = prediction();
    p.max_surprise_rate = 1000;
    assert!(p.validate().is_err());
    p = prediction();
    p.expect.clear();
    assert!(p.validate().is_err());
    p = prediction();
    let mut extra = rule();
    extra.id = "steady".into();
    extra.expect[0].value = coglet_hub::gate::statements::Scalar::Integer(0);
    p.expect.push(extra);
    p.max_surprise_rate = 500;
    assert!(matches!(
        score_live_try(&p, &[step(0, 0), step(1, 0)]),
        TryResult::Passed(_)
    ));
    p.max_surprise_rate = 499;
    assert!(matches!(
        score_live_try(&p, &[step(0, 0), step(1, 0)]),
        TryResult::Failed(_)
    ));
}
