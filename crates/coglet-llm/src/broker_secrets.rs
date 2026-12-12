//! Host-only `token-broker` secret accessor (Unix). Call only on a blocking outbox worker.
//!
//! Application secrets are never read from AWS Secrets Manager; every lookup runs
//! `token-broker exec --scope <scope> -- <reader> <ENV>` afresh, so rotation needs no
//! restart and nothing is cached.
use crate::{Result, http::SecretStore};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fmt,
    io::{ErrorKind, Read},
    os::{fd::OwnedFd, unix::net::UnixStream, unix::process::CommandExt},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const UNAVAILABLE: &str = "broker secret unavailable";
const MAX_SECRET: usize = 16_384;
/// Broker scope that vends the subscription pool token (`COGLET_POOL_LLM_TOKEN`).
pub const POOL_LLM_SCOPE: &str = "user/coglet-pool-llm-token";
/// Environment variable the broker injects for [`POOL_LLM_SCOPE`].
pub const POOL_LLM_ENV: &str = "COGLET_POOL_LLM_TOKEN";
/// Broker scope that vends the coglet Gemini API key (`GEMINI_API_KEY`).
pub const GEMINI_SCOPE: &str = "user/coglet-gemini-api-key";
/// Environment variable the broker injects for [`GEMINI_SCOPE`].
pub const GEMINI_ENV: &str = "GEMINI_API_KEY";
const DEFAULT_REASON: &str = "coglet llm secret read";
// Prints exactly the named variable (no trailing newline) from the broker-injected
// child environment. The broker's stdout is a private socket owned by this accessor.
const READ_ENV: &str = "printf %s \"$(printenv \"$1\")\"";

/// Host-owned binding of one logical secret name to a broker scope and the
/// environment variable the broker injects for it. Never guest/wire controlled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrokerSecret {
    pub scope: String,
    pub env: String,
}
impl BrokerSecret {
    pub fn new(scope: impl Into<String>, env: impl Into<String>) -> Self {
        Self {
            scope: scope.into(),
            env: env.into(),
        }
    }
}

/// Exact host-owned logical-name -> broker scope allowlist. No caching.
/// Debug intentionally omits configuration, arguments, scopes and values.
pub struct TokenBrokerStore {
    secrets: BTreeMap<String, BrokerSecret>,
    executable: OsString,
    arguments: Vec<OsString>,
    reader: Vec<OsString>,
    reason: String,
    timeout: Duration,
}
impl fmt::Debug for TokenBrokerStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TokenBrokerStore { configuration: [REDACTED] }")
    }
}
impl TokenBrokerStore {
    /// Production boundary: `token-broker exec --scope S --reason R -- sh -c
    /// 'printf %s "$(printenv "$1")"' sh ENV`. The host must trust PATH and the
    /// enrolled broker identity; scopes are never endpoints.
    pub fn new(secrets: BTreeMap<String, BrokerSecret>, timeout: Duration) -> Result<Self> {
        Self::with_executable(secrets, timeout, "token-broker".into(), Vec::new())
    }

    /// Trusted local injection seam for an absolute broker path or executable
    /// fixture. Prefix arguments are host authority, never guest/request fields.
    /// No shell interprets the broker command line. Production callers should
    /// normally use `new`.
    pub fn with_executable(
        secrets: BTreeMap<String, BrokerSecret>,
        timeout: Duration,
        executable: OsString,
        arguments: Vec<OsString>,
    ) -> Result<Self> {
        let sane = |s: &str| !s.is_empty() && !s.starts_with('-') && !s.contains('\0');
        if secrets.is_empty()
            || secrets.iter().any(|(name, s)| {
                name.is_empty()
                    || !sane(&s.scope)
                    || !sane(&s.env)
                    || !s
                        .env
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            })
            || timeout.is_zero()
            || Instant::now().checked_add(timeout).is_none()
            || executable.is_empty()
        {
            return Err("invalid broker secret policy".into());
        }
        Ok(Self {
            secrets,
            executable,
            arguments,
            reader: vec!["/bin/sh".into(), "-c".into(), READ_ENV.into(), "sh".into()],
            reason: DEFAULT_REASON.into(),
            timeout,
        })
    }

    /// Replace the child command that prints the injected variable (argv before
    /// the variable name) and the broker audit reason. Host-only.
    pub fn with_reader(mut self, reader: Vec<OsString>, reason: &str) -> Result<Self> {
        if reader.is_empty() || reason.is_empty() || reason.contains('\0') {
            return Err("invalid broker secret policy".into());
        }
        self.reader = reader;
        self.reason = reason.into();
        Ok(self)
    }

    fn fetch(&self, secret: &BrokerSecret) -> Result<String> {
        // A nonblocking socket avoids detached reader threads and remains bounded
        // even when a misbehaving executable leaves stdout open in a descendant.
        let deadline = Instant::now() + self.timeout;
        let (mut reader, writer) = UnixStream::pair().map_err(|_| UNAVAILABLE)?;
        reader.set_nonblocking(true).map_err(|_| UNAVAILABLE)?;
        let mut command = Command::new(&self.executable);
        command
            .args(&self.arguments)
            .args(["exec", "--scope"])
            .arg(&secret.scope)
            .args(["--reason"])
            .arg(&self.reason)
            .arg("--")
            .args(&self.reader)
            .arg(&secret.env);
        command
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::from(OwnedFd::from(writer)));
        // A distinct process group permits bounded cleanup of the broker's
        // subprocess tree (including approval polling), not only its parent.
        command.process_group(0);
        let mut child = command.spawn().map_err(|_| UNAVAILABLE)?;
        drop(command);
        let mut raw = Vec::new();
        let mut eof = false;
        let outcome = loop {
            if Instant::now() >= deadline {
                break Err(UNAVAILABLE.into());
            }
            let mut buf = [0; 4096];
            match reader.read(&mut buf) {
                Ok(0) => eof = true,
                Ok(n) => {
                    if raw.len() + n > MAX_SECRET {
                        break Err(UNAVAILABLE.into());
                    }
                    raw.extend_from_slice(&buf[..n]);
                    continue;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => break Err(UNAVAILABLE.into()),
            }
            match child.try_wait() {
                Ok(Some(status)) if !status.success() => break Err(UNAVAILABLE.into()),
                Ok(Some(_)) if eof => break parse_key(&raw),
                Ok(_) => {}
                Err(_) => break Err(UNAVAILABLE.into()),
            }
            thread::sleep(
                Duration::from_millis(2).min(deadline.saturating_duration_since(Instant::now())),
            );
        };
        // No detached reader or broker subprocess can hold the secret custody
        // boundary open after this returns. Never include raw output in errors.
        // SAFETY: plain signal syscall on the process group this call created.
        unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) };
        let _ = child.kill();
        let _ = child.wait();
        outcome
    }
}
impl SecretStore for TokenBrokerStore {
    fn get(&mut self, name: &str) -> Result<String> {
        let secret = self.secrets.get(name).ok_or(UNAVAILABLE)?;
        self.fetch(secret)
    }
}

fn parse_key(raw: &[u8]) -> Result<String> {
    let key = std::str::from_utf8(raw).map_err(|_| UNAVAILABLE)?;
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(UNAVAILABLE.into());
    }
    Ok(key.to_owned())
}
