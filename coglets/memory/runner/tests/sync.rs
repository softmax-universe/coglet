//! `brain_sync_never_pushes`: real read-only Git transport against a synthetic
//! upstream. Upstream ref and object custody is fingerprinted from an independent
//! reopen before and after successful syncs, a restart (fresh process state and
//! reopened mirror), and every fault path; a positive control proves that the
//! fingerprint does detect an actual push.
use coglet_hub::memory_boundary::SourceBinding;
use coglet_memory::index::{Index, MAX_TEXT_BYTES, Origin};
use coglet_memory_runner::{TrustedLocal, sync};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

fn run(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args([
            "-c",
            "user.name=synthetic",
            "-c",
            "user.email=synthetic@example.invalid",
            "-c",
            "init.defaultBranch=main",
            "-c",
            "protocol.file.allow=always",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?} failed");
    String::from_utf8(out.stdout).unwrap()
}

/// Every file under the upstream repository (refs, packed-refs, objects, config,
/// hooks...) by relative path -> bytes. Read through a fresh traversal each time.
fn fingerprint(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).unwrap() {
            let e = e.unwrap();
            let ty = e.file_type().unwrap();
            if ty.is_dir() {
                stack.push(e.path());
            } else {
                out.insert(
                    e.path().strip_prefix(root).unwrap().to_path_buf(),
                    std::fs::read(e.path()).unwrap(),
                );
            }
        }
    }
    out
}

/// Independently reopened upstream ref custody via a separate git process.
fn refs(upstream: &Path) -> String {
    run(
        upstream,
        &["for-each-ref", "--format=%(refname) %(objectname)"],
    )
}

fn binding() -> SourceBinding {
    SourceBinding {
        source: "synthetic-brain".into(),
        target: "coglet:synthetic".into(),
        owner: "synthetic-owner".into(),
        scope: "household".into(),
        generation: 3,
    }
}

fn admin() -> TrustedLocal {
    // Synthetic fixture is itself the authenticated trusted-local embedding.
    unsafe { TrustedLocal::from_authenticated_embedding() }
}

struct Fixture {
    _root: tempfile::TempDir,
    upstream: PathBuf,
    work: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let upstream = root.path().join("upstream.git");
        let work = root.path().join("work");
        std::fs::create_dir_all(&upstream).unwrap();
        run(&upstream, &["init", "--quiet", "--bare"]);
        run(
            root.path(),
            &["clone", "--quiet", upstream.to_str().unwrap(), "work"],
        );
        std::fs::create_dir_all(work.join("notes")).unwrap();
        std::fs::write(work.join("notes/moon.md"), "synthetic blue moon").unwrap();
        std::fs::write(work.join("notes/sun.md"), "synthetic yellow sun").unwrap();
        std::fs::write(work.join("README.txt"), "not a record").unwrap();
        run(&work, &["add", "-A"]);
        run(&work, &["commit", "--quiet", "-m", "synthetic"]);
        run(
            &work,
            &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
        );
        // Fault branches: a symlink entry and an oversized record.
        run(&work, &["checkout", "--quiet", "-b", "symlink"]);
        std::os::unix::fs::symlink("moon.md", work.join("notes/link.md")).unwrap();
        run(&work, &["add", "-A"]);
        run(&work, &["commit", "--quiet", "-m", "symlink"]);
        run(
            &work,
            &["push", "--quiet", "origin", "HEAD:refs/heads/symlink"],
        );
        run(&work, &["checkout", "--quiet", "main"]);
        run(&work, &["checkout", "--quiet", "-b", "oversized"]);
        std::fs::write(work.join("notes/big.md"), "x".repeat(MAX_TEXT_BYTES + 1)).unwrap();
        run(&work, &["add", "-A"]);
        run(&work, &["commit", "--quiet", "-m", "oversized"]);
        run(
            &work,
            &["push", "--quiet", "origin", "HEAD:refs/heads/oversized"],
        );
        run(&work, &["checkout", "--quiet", "main"]);
        Self {
            _root: root,
            upstream,
            work,
        }
    }
}

#[test]
fn brain_sync_never_pushes() {
    let f = Fixture::new();
    let mirror = f.work.parent().unwrap().join("mirror.git");
    let url = f.upstream.to_str().unwrap().to_owned();
    let before = fingerprint(&f.upstream);
    let before_refs = refs(&f.upstream);
    let d = Duration::from_secs(30);

    // Authorized positive: exact commit and imported, binding-classified records.
    let snap = sync::fetch(&admin(), &url, "main", &mirror, &binding(), d).unwrap();
    let main_oid = run(&f.upstream, &["rev-parse", "refs/heads/main"]);
    assert_eq!(snap.commit, main_oid.trim());
    let ids: Vec<&str> = snap.records.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["notes/moon.md", "notes/sun.md"]);
    for r in &snap.records {
        assert_eq!(r.provenance.origin, Origin::Imported);
        assert_eq!(r.provenance.source_id, "synthetic-brain");
        assert_eq!((r.revision, r.provenance.source_generation), (3, 3));
    }
    // Synced records feed the unmodified finite index profile.
    let index = Index::build(1, snap.records.clone()).unwrap();
    assert_eq!(index.query("blue moon", 8).unwrap().len(), 1);

    // Mirror holds no remote/push target; mirror-local writes do not reach upstream.
    assert!(run(&mirror, &["remote"]).is_empty());
    run(
        &mirror,
        &["update-ref", "refs/heads/local-only", &snap.commit],
    );

    // Restart: fresh call reopening the existing mirror, file:// form.
    let again = sync::fetch(
        &admin(),
        &format!("file://{url}"),
        "main",
        &mirror,
        &binding(),
        d,
    )
    .unwrap();
    assert_eq!(again.commit, snap.commit);
    assert_eq!(again.records, snap.records);

    // Fault paths fail closed without touching upstream.
    let faults: [(&str, &str); 6] = [
        (url.as_str(), "symlink"),
        (url.as_str(), "oversized"),
        (url.as_str(), "missing-branch"),
        ("/nonexistent/upstream.git", "main"),
        ("https://user:synthetic@example.invalid/a.git", "main"),
        (url.as_str(), "--upload-pack=touch"),
    ];
    for (u, b) in faults {
        assert!(
            sync::fetch(&admin(), u, b, &mirror, &binding(), d).is_err(),
            "{u} {b}"
        );
    }
    // Deadline fault: an already expired deadline kills/refuses.
    assert!(sync::fetch(&admin(), &url, "main", &mirror, &binding(), Duration::ZERO).is_err());
    // A mirror that has been given a remote is refused rather than used.
    let tampered = f.work.parent().unwrap().join("tampered.git");
    run(
        f.work.parent().unwrap(),
        &["init", "--quiet", "--bare", "tampered.git"],
    );
    run(&tampered, &["remote", "add", "origin", &url]);
    assert!(sync::fetch(&admin(), &url, "main", &tampered, &binding(), d).is_err());

    // Independent reopen: upstream refs and every byte unchanged.
    assert_eq!(refs(&f.upstream), before_refs);
    assert_eq!(fingerprint(&f.upstream), before);

    // Positive coverage control: an actual push IS detected by both checks.
    std::fs::write(f.work.join("notes/moon.md"), "synthetic changed").unwrap();
    run(&f.work, &["commit", "--quiet", "-am", "push control"]);
    run(
        &f.work,
        &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
    );
    assert_ne!(refs(&f.upstream), before_refs);
    assert_ne!(fingerprint(&f.upstream), before);
}
