//! Read-only classified brain sync adapter (ADR-0048 import path).
//!
//! Fetch-only: this module has no push, remote-configuration or credential API.
//! The upstream URL is passed per invocation (never persisted as a named remote,
//! so no stored push target exists), credential-bearing URLs are refused, Git's
//! global/system configuration, hooks and interactive prompts are disabled, and
//! only `file` and `https` transports are allowed. Imported bytes land in a local
//! bare mirror under the embedding's trusted directory; turning them into memory
//! records still goes through `QueryPlan`/Store admission.
use crate::TrustedLocal;
use anyhow::{Result, anyhow, ensure};
use std::{path::Path, process::Command};

const MAX_URL: usize = 512;
const MAX_BRANCH: usize = 128;

/// Validated fetch source. Constructing it never contacts the network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadOnlyRemote {
    url: String,
}
impl ReadOnlyRemote {
    /// Accepts `file://` and `https://` URLs without userinfo, query or fragment.
    pub fn new(url: &str) -> Result<Self> {
        ensure!(!url.is_empty() && url.len() <= MAX_URL, "invalid remote");
        ensure!(url.bytes().all(|b| b.is_ascii_graphic()), "invalid remote");
        let rest = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("file://"))
            .ok_or_else(|| anyhow!("unsupported transport"))?;
        let authority = rest.split('/').next().unwrap_or("");
        ensure!(
            !authority.contains('@'),
            "credential-bearing remote refused"
        );
        ensure!(
            !url.contains('?') && !url.contains('#') && !url.contains("::"),
            "invalid remote"
        );
        Ok(Self { url: url.into() })
    }
}

/// Exact fetched upstream commit for the requested branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncedTip {
    pub branch: String,
    pub commit: String,
}

fn branch_ok(b: &str) -> bool {
    !b.is_empty()
        && b.len() <= MAX_BRANCH
        && !b.starts_with('-')
        && !b.starts_with('/')
        && !b.ends_with('/')
        && !b.ends_with(".lock")
        && !b.contains("..")
        && !b.contains("//")
        && b.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'/'))
}

fn git(mirror: &Path) -> Command {
    let mut c = Command::new("git");
    c.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_ASKPASS", "/bin/false")
        .env("SSH_ASKPASS", "/bin/false")
        .arg("--git-dir")
        .arg(mirror)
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
            "transfer.fsckObjects=true",
        ]);
    c
}

fn run(mut c: Command) -> Result<String> {
    let out = c
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|_| anyhow!("git unavailable"))?;
    // Never echo Git stderr: it can contain remote-provided text.
    ensure!(out.status.success(), "git operation failed");
    String::from_utf8(out.stdout).map_err(|_| anyhow!("invalid git output"))
}

/// Fetch one upstream branch into `mirror` (a bare repository, created if
/// absent) as `refs/remotes/upstream/<branch>`. Never pushes, never writes remote
/// configuration, and never transmits local refs or objects.
pub fn sync_read_only(
    _admin: &TrustedLocal,
    remote: &ReadOnlyRemote,
    mirror: &Path,
    branch: &str,
) -> Result<SyncedTip> {
    ensure!(branch_ok(branch), "invalid branch");
    if !mirror.join("HEAD").is_file() {
        let mut init = Command::new("git");
        init.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(["init", "--bare", "-q", "--template="])
            .arg(mirror);
        run(init)?;
    }
    let mut fetch = git(mirror);
    fetch
        .args([
            "fetch",
            "--no-tags",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--quiet",
            "--",
            &remote.url,
        ])
        .arg(format!(
            "+refs/heads/{branch}:refs/remotes/upstream/{branch}"
        ));
    run(fetch)?;
    let mut tip = git(mirror);
    tip.args(["rev-parse", "--verify", "--quiet"])
        .arg(format!("refs/remotes/upstream/{branch}^{{commit}}"));
    let commit = run(tip)?.trim().to_owned();
    ensure!(
        commit.len() >= 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid tip"
    );
    Ok(SyncedTip {
        branch: branch.into(),
        commit,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_and_branch_validation_refuses_credentials_and_options() {
        assert!(ReadOnlyRemote::new("file:///tmp/upstream.git").is_ok());
        assert!(ReadOnlyRemote::new("https://example.invalid/brain.git").is_ok());
        for bad in [
            "https://user:token@example.invalid/x.git",
            "https://token@example.invalid/x.git",
            "ssh://example.invalid/x.git",
            "ext::sh -c x",
            "http://example.invalid/x.git",
            "https://example.invalid/x.git?t=1",
            "/tmp/upstream.git",
            "",
        ] {
            assert!(ReadOnlyRemote::new(bad).is_err(), "{bad}");
        }
        assert!(branch_ok("main") && branch_ok("brain/household"));
        for bad in ["", "-u", "a..b", "/x", "x/", "a b", "x.lock", "a//b"] {
            assert!(!branch_ok(bad), "{bad}");
        }
    }
}
