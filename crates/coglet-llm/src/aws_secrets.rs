//! Host-only AWS CLI secret accessor (Unix). Call only on a blocking outbox worker.
use crate::{Result, http::SecretStore};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fmt,
    io::{ErrorKind, Read},
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const UNAVAILABLE: &str = "AWS secret unavailable";
const MAX_STDOUT: usize = 131_072;

/// Exact host-owned logical-name -> opaque AWS secret ID allowlist. No caching.
/// Ambient AWS credentials/region are resolved by the CLI, never by the guest.
/// Debug intentionally omits configuration, arguments, identities and values.
pub struct AwsSecretStore {
    identities: BTreeMap<String, String>,
    executable: OsString,
    arguments: Vec<OsString>,
    timeout: Duration,
}
impl fmt::Debug for AwsSecretStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AwsSecretStore { configuration: [REDACTED] }")
    }
}
impl AwsSecretStore {
    /// Production boundary: `aws secretsmanager get-secret-value --secret-id ID
    /// --version-stage AWSCURRENT --output json`. The host must trust PATH and
    /// ambient AWS config (including credential_process); IDs are not endpoints.
    pub fn new(identities: BTreeMap<String, String>, timeout: Duration) -> Result<Self> {
        Self::with_executable(identities, timeout, "aws".into(), Vec::new())
    }

    /// Trusted local injection seam for an absolute CLI path or executable fixture.
    /// Prefix arguments are host authority, never guest/request fields. No shell
    /// is invoked. Production callers should normally use `new`.
    pub fn with_executable(
        identities: BTreeMap<String, String>,
        timeout: Duration,
        executable: OsString,
        arguments: Vec<OsString>,
    ) -> Result<Self> {
        if identities.is_empty()
            || identities.iter().any(|(name, id)| {
                name.is_empty() || id.is_empty() || id.starts_with('-') || id.contains('\0')
            })
            || timeout.is_zero()
            || Instant::now().checked_add(timeout).is_none()
            || executable.is_empty()
        {
            return Err("invalid AWS secret policy".into());
        }
        Ok(Self {
            identities,
            executable,
            arguments,
            timeout,
        })
    }

    fn fetch(&self, id: &str) -> Result<String> {
        // A nonblocking socket avoids detached reader threads and remains bounded
        // even when a misbehaving executable leaves stdout open in a descendant.
        let deadline = Instant::now() + self.timeout;
        let (mut reader, writer) = UnixStream::pair().map_err(|_| UNAVAILABLE)?;
        reader.set_nonblocking(true).map_err(|_| UNAVAILABLE)?;
        let mut command = Command::new(&self.executable);
        command.args(&self.arguments).args([
            "secretsmanager",
            "get-secret-value",
            "--secret-id",
            id,
            "--version-stage",
            "AWSCURRENT",
            "--output",
            "json",
        ]);
        command
            .env("AWS_PAGER", "")
            .env("AWS_CLI_AUTO_PROMPT", "off")
            .env("AWS_MAX_ATTEMPTS", "1")
            .env("AWS_IGNORE_CONFIGURED_ENDPOINT_URLS", "true")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::from(OwnedFd::from(writer)));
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
                    if raw.len() + n > MAX_STDOUT {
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
                Ok(Some(_)) if eof => break parse_secret(&raw),
                Ok(_) => {}
                Err(_) => break Err(UNAVAILABLE.into()),
            }
            thread::sleep(
                Duration::from_millis(2).min(deadline.saturating_duration_since(Instant::now())),
            );
        };
        // Reap the direct CLI process on every path, including overflow/deadline.
        let _ = child.kill();
        let _ = child.wait();
        outcome
    }
}
impl SecretStore for AwsSecretStore {
    fn get(&mut self, name: &str) -> Result<String> {
        let id = self.identities.get(name).ok_or(UNAVAILABLE)?;
        self.fetch(id)
    }
}

// Parse the top-level object field by field so duplicate keys cannot silently
// replace SecretString/SecretBinary. Ordinary AWS metadata is allowed.
fn parse_secret(raw: &[u8]) -> Result<String> {
    fn whitespace(raw: &mut &[u8]) {
        while raw
            .first()
            .is_some_and(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        {
            *raw = &raw[1..];
        }
    }
    fn value(raw: &mut &[u8]) -> Result<Value> {
        whitespace(raw);
        let mut stream = serde_json::Deserializer::from_slice(raw).into_iter::<Value>();
        let value = stream.next().ok_or(UNAVAILABLE)?.map_err(|_| UNAVAILABLE)?;
        *raw = &raw[stream.byte_offset()..];
        whitespace(raw);
        Ok(value)
    }
    let mut raw = raw;
    whitespace(&mut raw);
    if raw.first() != Some(&b'{') {
        return Err(UNAVAILABLE.into());
    }
    raw = &raw[1..];
    whitespace(&mut raw);
    let mut fields = BTreeMap::new();
    if raw.first() != Some(&b'}') {
        loop {
            let Value::String(key) = value(&mut raw)? else {
                return Err(UNAVAILABLE.into());
            };
            if raw.first() != Some(&b':') {
                return Err(UNAVAILABLE.into());
            }
            raw = &raw[1..];
            let item = value(&mut raw)?;
            if fields.insert(key, item).is_some() {
                return Err(UNAVAILABLE.into());
            }
            if raw.first() != Some(&b',') {
                break;
            }
            raw = &raw[1..];
        }
    }
    if raw.first() != Some(&b'}') {
        return Err(UNAVAILABLE.into());
    }
    raw = &raw[1..];
    whitespace(&mut raw);
    if !raw.is_empty() || fields.contains_key("SecretBinary") {
        return Err(UNAVAILABLE.into());
    }
    match fields.remove("SecretString") {
        Some(Value::String(secret))
            if !secret.is_empty()
                && !secret.chars().any(char::is_control)
                && !secret.trim_start().starts_with(['{', '[']) =>
        {
            Ok(secret)
        }
        _ => Err(UNAVAILABLE.into()),
    }
}
