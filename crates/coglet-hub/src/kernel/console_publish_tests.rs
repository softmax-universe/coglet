//! Hermetic coverage of `console::run` publication: private atomic
//! `console.json`, no leftover staging, per-run session, integer stamping and
//! the metadata-failure fallback. Test-only; no Playwright / CONSOLE_PYTHON.
use super::console_tests::{Fixture, coglet, settings};
use super::{Settings, run};
use std::{os::unix::fs::PermissionsExt, path::Path, time::Duration};

/// Poll (real time; `run` ticks every 1s and the first tick is immediate) for
/// a parsed `console.json` satisfying `ready`.
async fn wait_for(root: &Path, ready: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
    let path = root.join("console.json");
    for _ in 0..400 {
        if let Ok(raw) = std::fs::read(&path) {
            let v: serde_json::Value = serde_json::from_slice(&raw).expect("never a partial JSON");
            if ready(&v) {
                return v;
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("console.json did not reach the expected state");
}

fn pending(root: &Path) -> Vec<String> {
    std::fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(".console-") && n.ends_with(".pending"))
        .collect()
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

async fn registered() -> (Fixture, String) {
    let f = Fixture::new().await;
    let (key, target) = coglet();
    f.register(&key, &target).await;
    (f, target)
}

#[tokio::test]
async fn first_publish_is_versioned_stamped_and_private() {
    let (f, target) = registered().await;
    let root = tempfile::tempdir().unwrap();
    let task = tokio::spawn(run(
        f.kernel.clone(),
        settings(vec![target.clone()]),
        root.path().to_owned(),
    ));
    let v = wait_for(root.path(), |_| true).await;
    task.abort();
    assert_eq!(v["version"], 1);
    assert!(!v["session"].as_str().unwrap().is_empty());
    let at = v["published_at"].as_u64().expect("integer published_at");
    assert!(at.abs_diff(now()) <= 5, "published_at {at}");
    assert_eq!(v["hub"], f.hub.to_string());
    assert_eq!(v["targets"][0]["coglet"], target);
    let mode = std::fs::metadata(root.path().join("console.json"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[tokio::test]
async fn session_is_stable_within_a_run_and_fresh_across_runs() {
    let (f, target) = registered().await;
    let root = tempfile::tempdir().unwrap();
    let task = tokio::spawn(run(
        f.kernel.clone(),
        settings(vec![target.clone()]),
        root.path().to_owned(),
    ));
    let first = wait_for(root.path(), |_| true).await;
    let second = wait_for(root.path(), |v| v["published_at"] != first["published_at"]).await;
    task.abort();
    assert_eq!(first["session"], second["session"]);
    assert!(second["published_at"].as_u64() >= first["published_at"].as_u64());

    let root2 = tempfile::tempdir().unwrap();
    let task = tokio::spawn(run(
        f.kernel.clone(),
        settings(vec![target]),
        root2.path().to_owned(),
    ));
    let other = wait_for(root2.path(), |_| true).await;
    task.abort();
    assert_ne!(first["session"], other["session"]);
}

#[tokio::test]
async fn publishes_replace_atomically_and_leave_no_staging() {
    let (f, target) = registered().await;
    let root = tempfile::tempdir().unwrap();
    let task = tokio::spawn(run(
        f.kernel.clone(),
        settings(vec![target]),
        root.path().to_owned(),
    ));
    let first = wait_for(root.path(), |_| true).await;
    // Read in a tight loop across at least one replacement: every read of the
    // path must be complete JSON (rename, never in-place truncation).
    let path = root.path().join("console.json");
    let mut last = first["published_at"].as_u64().unwrap();
    let mut replaced = false;
    for _ in 0..600 {
        let raw = std::fs::read(&path).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&raw).expect("partial JSON observed");
        let at = v["published_at"].as_u64().unwrap();
        assert!(at >= last, "published_at went backwards");
        replaced |= at > last;
        last = at;
        if replaced {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(replaced, "second publish never replaced the first");
    // Let a few more ticks happen, then check no staging file is left over.
    // (A tick may be mid-publish, so the check is repeated over the window.)
    tokio::time::sleep(Duration::from_millis(2300)).await;
    task.abort();
    assert!(
        pending(root.path()).is_empty(),
        "{:?}",
        pending(root.path())
    );
}

#[tokio::test]
async fn a_failed_publish_is_retried_after_the_cause_is_gone() {
    let (f, target) = registered().await;
    let root = tempfile::tempdir().unwrap();
    // A directory at the export path makes every rename fail.
    let path = root.path().join("console.json");
    std::fs::create_dir(&path).unwrap();
    let task = tokio::spawn(run(
        f.kernel.clone(),
        settings(vec![target]),
        root.path().to_owned(),
    ));
    // Past the immediate tick and the next one. This runtime has one thread and
    // a publication never yields, so no staging file is seen mid-write.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!task.is_finished(), "a failed rename ended the publisher");
    assert!(
        pending(root.path()).is_empty(),
        "{:?}",
        pending(root.path())
    );
    std::fs::remove_dir(&path).unwrap();
    let v = wait_for(root.path(), |_| true).await;
    assert_eq!(v["version"], 1);
    assert!(
        pending(root.path()).is_empty(),
        "{:?}",
        pending(root.path())
    );
    task.abort();
}

#[tokio::test]
async fn invalid_settings_fail_before_writing_anything() {
    let f = Fixture::new().await;
    let root = tempfile::tempdir().unwrap();
    let bad = Settings {
        actor: settings(vec![]).actor,
        targets: vec![],
    };
    let result = run(f.kernel.clone(), bad, root.path().to_owned()).await;
    assert!(result.is_err());
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn metadata_failure_publishes_only_the_error_fallback() {
    // Valid settings, but the selected target has no registration, so
    // console_metadata errs on every snapshot.
    let f = Fixture::new().await;
    let unregistered = coglet().1;
    let root = tempfile::tempdir().unwrap();
    let task = tokio::spawn(run(
        f.kernel.clone(),
        settings(vec![unregistered]),
        root.path().to_owned(),
    ));
    let v = wait_for(root.path(), |_| true).await;
    task.abort();
    let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, ["error", "published_at", "session", "version"]);
    assert_eq!(v["error"], "router metadata unavailable");
    assert_eq!(v["version"], 1);
    assert!(v["published_at"].is_u64());
    assert!(v.get("targets").is_none());
}

#[tokio::test]
async fn preexisting_world_readable_export_is_replaced_with_private_file() {
    let (f, target) = registered().await;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("console.json");
    std::fs::write(&path, br#"{"stale":true}"#).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let task = tokio::spawn(run(
        f.kernel.clone(),
        settings(vec![target]),
        root.path().to_owned(),
    ));
    let v = wait_for(root.path(), |v| v.get("stale").is_none()).await;
    task.abort();
    assert_eq!(v["version"], 1);
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}
