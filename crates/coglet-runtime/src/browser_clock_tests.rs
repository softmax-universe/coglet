// Same-host epoch selection does not rebase history or import another now.
use super::*;

fn clean_setup() -> Value {
    let (_, mut setup) = fixture("browser-epoch-setup");
    setup["initial_files"].as_object_mut().unwrap().retain(|p, _| !p.starts_with("/data/"));
    setup["initial_actions"] = json!([]);
    setup["initial_effect_ids"]["actions"] = json!([]);
    setup
}
fn installed(path: &std::path::Path, setup: &Value) -> RuntimeService {
    let mut s = RuntimeService::open(path, setup, 128).unwrap();
    s.managed_install(&json!({"live_commit":"a".repeat(40)}), &"1".repeat(32)).unwrap();
    s
}
fn sampled(service: &mut RuntimeService, boot: &str, micros: u64) {
    let boot = boot.to_owned();
    service.test_clock_sample = Some(std::sync::Arc::new(move || Ok((boot.clone(), micros))));
}
#[test]
fn browser_epoch_fresh_join_uses_each_native_sample_and_survives_wal_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let setup = clean_setup();
    let mut origin = installed(&dir.path().join("origin"), &setup);
    sampled(&mut origin, "same-boot", 1_000);
    assert_eq!(origin.supervised_now().unwrap(), 0);
    let epoch = origin.browser_clock_epoch().unwrap();
    let path = dir.path().join("consumer");
    let mut consumer = installed(&path, &setup);
    sampled(&mut consumer, "same-boot", 9_000);
    assert_eq!(consumer.start_in_browser_clock_epoch(&epoch).unwrap(), 8_000);
    sampled(&mut origin, "same-boot", 8_000);
    assert_eq!(origin.supervised_clock_mapping().unwrap(), (7_000, 8_000));
    assert_eq!(consumer.supervised_clock_mapping().unwrap(), (8_000, 9_000));
    assert!(consumer.browser_clock_epoch().unwrap() == origin.browser_clock_epoch().unwrap());
    let before = std::fs::read(&path).unwrap();
    assert_eq!(consumer.start_in_browser_clock_epoch(&epoch).unwrap(), 8_000);
    assert_eq!(std::fs::read(&path).unwrap(), before, "idempotent validation must not rewrite");
    drop(consumer);
    let mut recovered = RuntimeService::open(&path, &setup, 128).unwrap();
    sampled(&mut recovered, "same-boot", 12_000);
    assert_eq!(recovered.supervised_clock_mapping().unwrap(), (11_000, 12_000));
    assert!(recovered.browser_clock_epoch().unwrap() == epoch);
    sampled(&mut recovered, "other-boot", 12_000);
    assert!(recovered.start_in_browser_clock_epoch(&epoch).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
}
#[test]
fn browser_epoch_incompatible_or_nonpristine_target_is_never_rebased() {
    let dir = tempfile::tempdir().unwrap();
    let setup = clean_setup();
    let mut origin = installed(&dir.path().join("origin"), &setup);
    sampled(&mut origin, "boot", 100);
    origin.supervised_now().unwrap();
    let epoch = origin.browser_clock_epoch().unwrap();
    let path = dir.path().join("consumer");
    let mut consumer = installed(&path, &setup);
    sampled(&mut consumer, "boot", 200);
    consumer.supervised_now().unwrap();
    let before = std::fs::read(&path).unwrap();
    assert!(consumer.start_in_browser_clock_epoch(&epoch).unwrap_err().contains("incompatible"));
    assert_eq!(consumer.supervised_clock_mapping().unwrap(), (0, 200));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    // Explicit controls for every prior-work class: none may infer an anchor.
    for kind in ["step", "time", "attempt", "action", "timer", "inbox", "source", "llm", "running"] {
        let p = dir.path().join(kind);
        let mut s = installed(&p, &setup);
        sampled(&mut s, "boot", 500);
        match kind {
            "step" => s.state.runtime.step = 1,
            "time" => s.state.runtime.time = 1,
            "attempt" => s.state.runtime.unresolved_attempt = Some(json!({})),
            "action" => { s.state.runtime.pending_actions.insert("old".into(), json!({})); },
            "timer" => { s.state.runtime.pending_timers.insert("old".into(), json!({})); },
            "inbox" => s.state.runtime.inbox_wakes.push_back(1),
            "source" => { s.state.surface_sequences.insert("old".into(), (1, 1)); },
            "llm" => { s.state.runtime.pending_llm.insert("old".into(), json!({})); },
            "running" => { s.managed_start().unwrap(); },
            _ => unreachable!(),
        }
        let before = std::fs::read(&p).unwrap();
        assert!(s.start_in_browser_clock_epoch(&epoch).is_err(), "must refuse {kind}");
        assert!(s.state.clock_anchor.is_none(), "must not retain anchor for {kind}");
        assert_eq!(std::fs::read(&p).unwrap(), before, "must not write {kind}");
    }
}
#[test]
fn browser_epoch_native_child_recovery_keeps_exact_common_relationship() {
    const ENV: &str = "COGLET_BROWSER_SHARED_CLOCK_CHILD";
    let setup = clean_setup();
    if let Some(dir) = std::env::var_os(ENV) {
        let dir = std::path::PathBuf::from(dir);
        let origin = RuntimeService::open(&dir.join("origin"), &setup, 128).unwrap();
        let consumer = RuntimeService::open(&dir.join("consumer"), &setup, 128).unwrap();
        assert!(origin.browser_clock_epoch().unwrap() == consumer.browser_clock_epoch().unwrap());
        for s in [&origin, &consumer] {
            let (logical, native) = s.supervised_clock_mapping().unwrap();
            let anchor = s.state.clock_anchor.as_ref().unwrap();
            assert_eq!(logical, anchor.at(&anchor.boot, native).unwrap());
        }
        println!("BROWSER_SHARED_EPOCH_CHILD_REOPENED_BOTH_REAL_WALS");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut origin = installed(&dir.path().join("origin"), &setup);
    origin.supervised_now().unwrap();
    let epoch = origin.browser_clock_epoch().unwrap();
    let mut consumer = installed(&dir.path().join("consumer"), &setup);
    consumer.start_in_browser_clock_epoch(&epoch).unwrap();
    drop((origin, consumer));
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "execution::clock::tests::browser_epoch::browser_epoch_native_child_recovery_keeps_exact_common_relationship", "--nocapture"])
        .env(ENV, dir.path()).output().unwrap();
    assert!(output.status.success(), "stdout={} stderr={}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("BROWSER_SHARED_EPOCH_CHILD_REOPENED_BOTH_REAL_WALS"), "{stdout}");
    assert!(stdout.contains("1 passed"), "{stdout}");
}
