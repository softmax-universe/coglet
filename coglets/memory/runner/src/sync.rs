//! Read-only Git source sync for imported memory records (ADR-0048 `brain_sync_never_pushes`).
//!
//! Fetch-only: this module has no push, remote-configuration or upstream write API.
//! It fetches one exact branch into a private local mirror under a fixed private
//! ref, then reads regular `.md` blobs from that commit into immutable imported
//! records. Git runs with a cleared environment, no system/global config, no hooks,
//! no credential helper, no prompts and an explicit protocol allowlist (`file`,
//! `https`). URLs carrying userinfo, query or fragment are refused, so no credential
//! bytes can enter argv, the mirror config or retained records.
//!
//! Classification labels (owner/scope/generation) come from the trusted embedding's
//! existing `SourceBinding`; sync does not grant or check authority. Authority is
//! still enforced by Store when the records are admitted through `QueryPlan`.
use anyhow::{Result, anyhow, bail, ensure};
use coglet_hub::memory_boundary::SourceBinding;
use coglet_memory::index::{
    IndexedRecord, MAX_ID_BYTES, MAX_RECORDS, MAX_TEXT_BYTES, MAX_TOTAL_TEXT_BYTES, Origin,
    Provenance,
};
use std::{
    io::Read,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use crate::TrustedLocal;

/// Private ref the fetched commit is stored under inside the local mirror.
pub const SYNC_REF: &str = "refs/coglet-sync/head";
const MAX_LISTING_BYTES: usize = 1 << 20;
const MAX_TREE_ENTRIES: usize = 4 * MAX_RECORDS;

/// Exact fetched source state. Records are imported, immutable and carry the
/// binding's owner/scope/generation; record IDs are the repository paths.
#[derive(Debug)]
pub struct Snapshot {
    pub commit: String,
    pub records: Vec<IndexedRecord>,
}

/// Fetch `branch` of `upstream` into `mirror` (created if absent) and read its
/// records. Fails closed on any unsupported URL/ref, special tree entry, size or
/// count bound, Git failure or deadline; a failure never writes upstream.
pub fn fetch(
    _admin: &TrustedLocal,
    upstream: &str,
    branch: &str,
    mirror: &Path,
    binding: &SourceBinding,
    deadline: Duration,
) -> Result<Snapshot> {
    validate_url(upstream)?;
    validate_branch(branch)?;
    let until = Instant::now() + deadline;
    if !mirror.join("HEAD").exists() {
        std::fs::create_dir_all(mirror)?;
        git(mirror, &["init", "--quiet", "--bare"], until, 4096)?;
    }
    // The mirror never holds a remote: fetch by explicit URL into a private ref.
    let remotes = git(mirror, &["remote"], until, 4096)?;
    ensure!(remotes.is_empty(), "mirror has configured remotes");
    let refspec = format!("+refs/heads/{branch}:{SYNC_REF}");
    git(
        mirror,
        &[
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-recurse-submodules",
            "--no-write-fetch-head",
            "--",
            upstream,
            &refspec,
        ],
        until,
        4096,
    )?;
    let commit = String::from_utf8(git(
        mirror,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{SYNC_REF}^{{commit}}"),
        ],
        until,
        128,
    )?)?
    .trim()
    .to_owned();
    ensure!(
        commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid commit"
    );
    let listing = git(
        mirror,
        &["ls-tree", "-r", "-z", "--full-tree", "-l", &commit],
        until,
        MAX_LISTING_BYTES,
    )?;
    let mut records = Vec::new();
    let mut total = 0usize;
    let entries: Vec<&[u8]> = listing
        .split(|b| *b == 0)
        .filter(|e| !e.is_empty())
        .collect();
    ensure!(entries.len() <= MAX_TREE_ENTRIES, "too many tree entries");
    for entry in entries {
        let tab = entry
            .iter()
            .position(|b| *b == b'\t')
            .ok_or_else(|| anyhow!("invalid tree entry"))?;
        let meta = std::str::from_utf8(&entry[..tab])?;
        let path = std::str::from_utf8(&entry[tab + 1..])?;
        let fields: Vec<&str> = meta.split_whitespace().collect();
        ensure!(fields.len() == 4, "invalid tree entry");
        let (mode, kind, oid, size) = (fields[0], fields[1], fields[2], fields[3]);
        // Symlinks and submodules are refused outright, not skipped.
        ensure!(
            matches!(mode, "100644" | "100755") && kind == "blob",
            "unsupported tree entry"
        );
        if !path.ends_with(".md") {
            continue;
        }
        ensure!(
            path.len() <= MAX_ID_BYTES && path.bytes().all(|b| b.is_ascii_graphic()),
            "unsupported record path"
        );
        let size: usize = size.parse()?;
        ensure!(size <= MAX_TEXT_BYTES, "record too large");
        total += size;
        ensure!(total <= MAX_TOTAL_TEXT_BYTES, "corpus too large");
        ensure!(records.len() < MAX_RECORDS, "too many records");
        let bytes = git(mirror, &["cat-file", "blob", oid], until, MAX_TEXT_BYTES)?;
        ensure!(bytes.len() == size, "blob size mismatch");
        records.push(IndexedRecord {
            id: path.to_owned(),
            text: String::from_utf8(bytes)?,
            revision: binding.generation,
            provenance: Provenance {
                origin: Origin::Imported,
                source_id: binding.source.clone(),
                source_generation: binding.generation,
                owner_principal: binding.owner.clone(),
                scope: binding.scope.clone(),
            },
        });
    }
    Ok(Snapshot { commit, records })
}

fn validate_url(url: &str) -> Result<()> {
    let rest = if let Some(r) = url.strip_prefix("https://") {
        r
    } else if let Some(r) = url.strip_prefix("file://") {
        r
    } else if url.starts_with('/') {
        url
    } else {
        bail!("unsupported upstream URL scheme");
    };
    ensure!(
        !rest.is_empty()
            && !rest.contains(['@', '?', '#', '\\'])
            && rest.bytes().all(|b| b.is_ascii_graphic()),
        "unsupported upstream URL"
    );
    Ok(())
}

fn validate_branch(branch: &str) -> Result<()> {
    ensure!(
        !branch.is_empty()
            && branch.len() <= 128
            && !branch.starts_with(['-', '/', '.'])
            && !branch.ends_with(['/', '.'])
            && !branch.contains("..")
            && !branch.contains("//")
            && !branch.contains("@{")
            && !branch.ends_with(".lock")
            && branch
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b)),
        "unsupported branch"
    );
    Ok(())
}

/// Run git against the mirror with a cleared, hook/credential/prompt-free
/// environment, bounded stdout and a hard deadline (child killed on expiry).
fn git(mirror: &Path, args: &[&str], until: Instant, max_out: usize) -> Result<Vec<u8>> {
    let mut cmd = Command::new("git");
    cmd.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "/bin/false")
        .env("GIT_DIR", mirror)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "credential.helper=",
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.file.allow=always",
            "-c",
            "protocol.https.allow=always",
            "-c",
            "http.followRedirects=false",
            "-c",
            "core.fsmonitor=false",
        ])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    ensure!(Instant::now() < until, "git deadline exceeded");
    let mut child = cmd.spawn()?;
    let mut stdout = child.stdout.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let r = (&mut stdout).take(max_out as u64 + 1).read_to_end(&mut out);
        // Drain anything beyond the cap so the child cannot block on a full pipe.
        let _ = std::io::copy(&mut stdout, &mut std::io::sink());
        r.map(|_| out)
    });
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            bail!("git deadline exceeded");
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let out = reader
        .join()
        .map_err(|_| anyhow!("git reader panicked"))??;
    ensure!(status.success(), "git {} failed", args[0]);
    ensure!(out.len() <= max_out, "git output too large");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn url_and_branch_policy_refuses_credentials_and_options() {
        for ok in [
            "/tmp/x.git",
            "file:///tmp/x.git",
            "https://example.invalid/a.git",
        ] {
            validate_url(ok).unwrap();
        }
        for bad in [
            "https://user:pw@example.invalid/a.git",
            "https://example.invalid/a.git?token=x",
            "ssh://example.invalid/a.git",
            "git://example.invalid/a.git",
            "ext::sh -c x",
            "--upload-pack=x",
            "relative/path",
            "file://",
        ] {
            assert!(validate_url(bad).is_err(), "{bad}");
        }
        for ok in ["main", "brain/sync-1"] {
            validate_branch(ok).unwrap();
        }
        for bad in [
            "", "-x", "a..b", "a@{1}", "a.lock", "/a", "a/", "a b", "a:b",
        ] {
            assert!(validate_branch(bad).is_err(), "{bad}");
        }
    }
}
