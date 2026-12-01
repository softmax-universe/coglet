//! `brain_sync_never_pushes`: real synthetic Git transport (file:// upload-pack)
//! against a bare upstream whose receive path is instrumented. Synthetic data only.
use coglet_memory_runner::{
    TrustedLocal,
    brain_sync::{ReadOnlyRemote, sync_read_only},
};
use std::{path::Path, process::Command};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
        .env("GIT_COMMITTER_NAME", "fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// Independent upstream state read by fresh git processes: every ref, every
/// object id reachable or not, and the receive-hook marker.
fn upstream_state(upstream: &Path) -> (String, String, bool) {
    let refs = git(
        upstream,
        &["for-each-ref", "--format=%(refname) %(objectname)"],
    );
    let mut objects: Vec<String> = git(
        upstream,
        &[
            "cat-file",
            "--batch-all-objects",
            "--batch-check=%(objectname)",
        ],
    )
    .lines()
    .map(str::to_owned)
    .collect();
    objects.sort();
    (
        refs,
        objects.join("\n"),
        upstream.join("receive-attempted").exists(),
    )
}

fn fixture_commit(work: &Path, upstream: &Path, name: &str, text: &str) -> String {
    std::fs::write(work.join(name), text).unwrap();
    git(work, &["add", name]);
    git(work, &["commit", "-q", "-m", name]);
    git(
        work,
        &[
            "push",
            "-q",
            upstream.to_str().unwrap(),
            "HEAD:refs/heads/main",
        ],
    );
    git(work, &["rev-parse", "HEAD"]).trim().to_owned()
}

#[test]
fn brain_sync_never_pushes() {
    let dir = tempfile::tempdir().unwrap();
    let upstream = dir.path().join("upstream.git");
    let work = dir.path().join("work");
    let mirror = dir.path().join("mirror.git");
    std::fs::create_dir(&work).unwrap();
    git(dir.path(), &["init", "-q", "--bare", "upstream.git"]);
    git(&work, &["init", "-q", "-b", "main"]);
    let first = fixture_commit(&work, &upstream, "note.md", "synthetic blue moon\n");
    // Instrument the receive path AFTER fixture setup: any later receive-pack
    // invocation (push) leaves a marker and is rejected.
    let hook = upstream.join("hooks/pre-receive");
    std::fs::write(
        &hook,
        "#!/bin/sh\ntouch \"$GIT_DIR/receive-attempted\"\nexit 1\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // Positive control: the instrumentation really observes a push attempt.
    let control = dir.path().join("control.git");
    git(dir.path(), &["init", "-q", "--bare", "control.git"]);
    std::fs::copy(&hook, control.join("hooks/pre-receive")).unwrap();
    let rejected = Command::new("git")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .arg("-C")
        .arg(&work)
        .args([
            "push",
            "-q",
            control.to_str().unwrap(),
            "HEAD:refs/heads/main",
        ])
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert!(
        control.join("receive-attempted").exists(),
        "instrumentation control"
    );

    let before = upstream_state(&upstream);
    assert!(!before.2);
    let admin = unsafe { TrustedLocal::from_authenticated_embedding() };
    let remote = ReadOnlyRemote::new(&format!("file://{}", upstream.display())).unwrap();
    let tip = sync_read_only(&admin, &remote, &mirror, "main").unwrap();
    assert_eq!(tip.commit, first);

    // Local-only history in the mirror must never reach upstream.
    let tree = git(&mirror, &["mktree"]).trim().to_owned();
    let local = git(
        &mirror,
        &[
            "commit-tree",
            &tree,
            "-p",
            &first,
            "-m",
            "local-only synthetic",
        ],
    )
    .trim()
    .to_owned();
    git(&mirror, &["update-ref", "refs/heads/main", &local]);
    git(&mirror, &["update-ref", "refs/heads/local-only", &local]);

    // Sync with local-only history present: upstream byte state is unchanged.
    let tip_again = sync_read_only(&admin, &remote, &mirror, "main").unwrap();
    assert_eq!(tip_again.commit, first);
    assert_eq!(upstream_state(&upstream), before, "sync mutated upstream");

    // Upstream advances by an upstream-side fetch (no receive-pack, hook stays
    // armed); a later sync picks up exactly that tip.
    std::fs::write(work.join("more.md"), "synthetic second note\n").unwrap();
    git(&work, &["add", "more.md"]);
    git(&work, &["commit", "-q", "-m", "more"]);
    let second = git(&work, &["rev-parse", "HEAD"]).trim().to_owned();
    git(
        &upstream,
        &[
            "fetch",
            "-q",
            work.to_str().unwrap(),
            "+refs/heads/main:refs/heads/main",
        ],
    );
    let advanced = upstream_state(&upstream);
    let tip2 = sync_read_only(&admin, &remote, &mirror, "main").unwrap();
    assert_eq!(tip2.commit, second);

    // Independent fresh reads (reopen): upstream unchanged by sync, no receive.
    let after = upstream_state(&upstream);
    assert_eq!(after, advanced, "sync mutated upstream");
    assert!(!after.2, "sync invoked receive-pack");
    assert!(
        Command::new("git")
            .arg("--git-dir")
            .arg(&upstream)
            .args(["cat-file", "-e", &local])
            .status()
            .map(|s| !s.success())
            .unwrap(),
        "local-only object reached upstream"
    );
    assert!(!after.0.contains("local-only"));
    // Mirror stores no remote/push configuration.
    let cfg = git(&mirror, &["config", "--list", "--local"]);
    assert!(
        !cfg.contains("remote.") && !cfg.contains("pushurl"),
        "{cfg}"
    );
    assert_eq!(
        git(&mirror, &["rev-parse", "refs/remotes/upstream/main"]).trim(),
        tip2.commit
    );

    // Credential-bearing URL refused before any process/mirror creation.
    let other = dir.path().join("other.git");
    assert!(ReadOnlyRemote::new("https://user:secret@example.invalid/brain.git").is_err());
    assert!(!other.exists());
}
