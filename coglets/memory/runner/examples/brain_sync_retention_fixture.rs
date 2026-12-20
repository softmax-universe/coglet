//! Synthetic-only executable bridge for the separately locked configured-host
//! integration rig. No production CLI or remote endpoint: fixed public fixture
//! content, local file:// transport, and the production fetch-only adapter.
use anyhow::{Context, Result, ensure};
use coglet_memory_runner::{
    TrustedLocal,
    brain_sync::{ReadOnlyRemote, sync_read_only},
};
use std::{io::Read, os::unix::fs::PermissionsExt, path::Path, process::Command};

const SEED: &[u8] = b"{\"id\":\"m1\",\"text\":\"synthetic note: the probe garden gate sticks\"}\n";
fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("git")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "synthetic")
        .env("GIT_AUTHOR_EMAIL", "synthetic@example.invalid")
        .env("GIT_COMMITTER_NAME", "synthetic")
        .env("GIT_COMMITTER_EMAIL", "synthetic@example.invalid")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .context("fixture git launch")?;
    ensure!(out.status.success(), "fixture git failed");
    Ok(out.stdout)
}
fn sync(root: &Path) -> Result<()> {
    // This executable is selected explicitly by a synthetic local test embedding;
    // it never authenticates a real caller or imports a caller-selected remote.
    let admin = unsafe { TrustedLocal::from_authenticated_embedding() };
    let remote = ReadOnlyRemote::new(&format!("file://{}", root.join("upstream.git").display()))?;
    sync_read_only(&admin, &remote, &root.join("mirror.git"), "main")?;
    Ok(())
}
fn inspect(bytes: &[u8], canary: &[u8]) -> Result<()> {
    for needle in [canary.to_vec(), hex::encode(canary).into_bytes()] {
        let count = |b: &[u8]| b.windows(needle.len()).filter(|w| *w == needle).count();
        ensure!(count(bytes) == 0, "synthetic credential retained");
        let mut probe = bytes.to_vec();
        probe.extend_from_slice(&needle);
        ensure!(count(&probe) == 1, "same-stream positive control");
    }
    Ok(())
}
fn scan_files(root: &Path, canary: &[u8]) -> Result<usize> {
    let mut n = 0;
    for e in std::fs::read_dir(root)? {
        let e = e?;
        let kind = e.file_type()?;
        ensure!(!kind.is_symlink(), "fixture symlink");
        if kind.is_dir() {
            n += scan_files(&e.path(), canary)?;
        } else {
            ensure!(kind.is_file(), "fixture special file");
            inspect(&std::fs::read(e.path())?, canary)?;
            n += 1;
        }
    }
    Ok(n)
}
fn objects(repo: &Path, canary: &[u8], require_seed: bool) -> Result<usize> {
    let ids = git(
        repo,
        &[
            "cat-file",
            "--batch-all-objects",
            "--batch-check=%(objectname)",
        ],
    )?;
    let ids = std::str::from_utf8(&ids)?;
    let mut n = 0;
    let mut public_blob = false;
    for id in ids.lines() {
        let kind = git(repo, &["cat-file", "-t", id])?;
        let bytes = git(repo, &["cat-file", std::str::from_utf8(&kind)?.trim(), id])?;
        public_blob |= bytes == SEED;
        inspect(&bytes, canary)?;
        n += 1;
    }
    ensure!(
        !require_seed || (n >= 3 && public_blob),
        "decompressed Git coverage control"
    );
    Ok(n)
}
fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next().context("fixture mode")?;
    let root = args.next().context("fixture root")?;
    ensure!(args.next().is_none(), "fixture arguments");
    let root = Path::new(&root).canonicalize()?;
    if mode == "prepare" {
        ensure!(
            std::fs::read_dir(&root)?.next().is_none(),
            "fresh fixture root required"
        );
        git(
            &root,
            &["init", "--bare", "-q", "--template=", "upstream.git"],
        )?;
        git(
            &root,
            &["init", "-q", "-b", "main", "--template=", "source"],
        )?;
        let source = root.join("source");
        std::fs::write(source.join("seed.jsonl"), SEED)?;
        git(&source, &["add", "seed.jsonl"])?;
        git(&source, &["commit", "-q", "-m", "synthetic public seed"])?;
        // Upstream fixture setup uses fetch, never a hidden push from the adapter.
        git(
            &root.join("upstream.git"),
            &[
                "fetch",
                "-q",
                source.to_str().context("fixture path")?,
                "+refs/heads/main:refs/heads/main",
            ],
        )?;
        let hook = root.join("upstream.git/hooks/pre-receive");
        std::fs::create_dir_all(hook.parent().unwrap())?;
        std::fs::write(
            &hook,
            b"#!/bin/sh\ntouch \"$GIT_DIR/receive-attempted\"\nexit 1\n",
        )?;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o700))?;
        git(
            &root,
            &["init", "--bare", "-q", "--template=", "control.git"],
        )?;
        let control = root.join("control.git");
        std::fs::create_dir_all(control.join("hooks"))?;
        std::fs::copy(&hook, control.join("hooks/pre-receive"))?;
        ensure!(
            git(
                &source,
                &[
                    "push",
                    "-q",
                    control.to_str().context("fixture path")?,
                    "HEAD:refs/heads/main"
                ]
            )
            .is_err(),
            "push control unexpectedly admitted"
        );
        ensure!(
            control.join("receive-attempted").is_file(),
            "receive instrumentation control"
        );
        sync(&root)?;
        let seed = git(
            &root.join("mirror.git"),
            &["show", "refs/remotes/upstream/main:seed.jsonl"],
        )?;
        ensure!(seed == SEED, "exact fetched memory seed");
        use std::io::Write;
        std::io::stdout().write_all(&seed)?;
    } else {
        ensure!(mode == "check", "fixture mode");
        let mut canary = Vec::new();
        std::io::stdin().take(513).read_to_end(&mut canary)?;
        ensure!(
            (16..=512).contains(&canary.len()),
            "bounded synthetic canary required"
        );
        let upstream = root.join("upstream.git");
        let before = (
            git(&upstream, &["show-ref"])?,
            git(
                &upstream,
                &[
                    "cat-file",
                    "--batch-all-objects",
                    "--batch-check=%(objectname)",
                ],
            )?,
        );
        sync(&root)?; // Fresh process, actual production adapter, same corpus.
        let mirror = root.join("mirror.git");
        let all_objects = || -> Result<usize> {
            Ok(objects(&mirror, &canary, true)?
                + objects(&upstream, &canary, true)?
                + objects(&root.join("source"), &canary, true)?
                + objects(&root.join("control.git"), &canary, false)?)
        };
        let before_pack = all_objects()?;
        let files_before = scan_files(&root, &canary)?;
        git(&mirror, &["repack", "-ad"])?;
        let after_pack = all_objects()?;
        let files_after = scan_files(&root, &canary)?;
        ensure!(
            before
                == (
                    git(&upstream, &["show-ref"])?,
                    git(
                        &upstream,
                        &[
                            "cat-file",
                            "--batch-all-objects",
                            "--batch-check=%(objectname)"
                        ]
                    )?
                ),
            "read-only sync modified upstream"
        );
        ensure!(
            !upstream.join("receive-attempted").exists(),
            "adapter attempted push"
        );
        let config = git(&mirror, &["config", "--local", "--list"])?;
        ensure!(
            !std::str::from_utf8(&config)?.contains("remote."),
            "stored remote credentials/config"
        );
        println!(
            "{{\"objects_before_repack\":{before_pack},\"objects_after_repack\":{after_pack},\"files_before_repack\":{files_before},\"files_after_repack\":{files_after},\"canary_occurrences\":0,\"receive_attempts\":0}}"
        );
    }
    Ok(())
}
